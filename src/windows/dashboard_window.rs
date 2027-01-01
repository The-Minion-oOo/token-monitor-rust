use super::activity::ActivityView;
mod devices;
mod header;
mod rates;
pub(super) use rates::Rates as NativeRates;
mod settings_popup;

use super::activity_stage::{self, Metric, Stage};
use super::appearance::Palette;
use super::billing::{self, Billing};
use super::codex_limits::claude::DashboardQuota;
use super::dashboard::{self, Overview, OverviewDetails, OverviewFrame};
use super::dashboard_backdrop::{self, Background};
use super::dashboard_history_summary::Summary;
use super::dashboard_limits::{Provider, claude_source};
use super::leaderboard::Leaderboard;
use super::limit_providers::{Entry, Place, Providers};
use super::native::HWND;
use super::{Action, BenchmarkEvent, Period, currency, emit_benchmark, profile_json, surface};
use super::{
    billing_calendar, billing_history, footer, model_intelligence, model_settings, recap,
    system_monitor,
};
use super::{
    dashboard_dates, dashboard_display_mode, dashboard_flow, dashboard_ribbon, dashboard_trends,
};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{install_sans, sans_style};
use crate::desktop_plugins::DashboardPage;
use crate::hub::DeviceReport;
use crate::hub::history::dashboard::{DeviceHistories, trends::TrendDays};
use crate::system_monitor::service::Monitor;
use crate::usage::{Collector, DetailReport, DetailSurface, DetailView};
use eframe::egui::{self, Context, ViewportBuilder, ViewportCommand, ViewportId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak, mpsc::Sender};
use std::time::{Duration, Instant};

pub(super) use devices::{
    Evidence as DeviceEvidence, Feed as DeviceFeed, LifetimeDays, Mode as DeviceMode, Picker,
    RetainedTrends, Source as DeviceSource, State as DeviceState, Usage as DeviceUsage,
};
pub(super) use header::{LayoutEvidence as HeaderLayout, action_background};
pub(super) use rates::View as ScopedRates;
pub(super) use settings_popup::{LayoutEvidence as SettingsLayout, Page as SettingsPage};

const DEFAULT_SIZE: [f32; 2] = [1180.0, 760.0];
const MINIMUM_SIZE: [f32; 2] = [720.0, 520.0];
const SAVE_DELAY: Duration = Duration::from_millis(350);

struct HostedPublication {
    next_refresh: Instant,
    feed: DeviceFeed,
    published: Option<Arc<crate::hub::Published>>,
}

pub(super) fn id() -> ViewportId {
    ViewportId::from_hash_of("separate-windows-dashboard")
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
struct Placement {
    position: [f32; 2],
    content_size: [f32; 2],
    outer_size: [f32; 2],
}

impl Placement {
    fn current(viewport: &egui::ViewportInfo, zoom: f32) -> Option<Self> {
        if viewport.minimized == Some(true)
            || viewport.maximized == Some(true)
            || viewport.fullscreen == Some(true)
        {
            return None;
        }
        let scale = viewport.native_pixels_per_point? * zoom;
        let outer = viewport.outer_rect?;
        let position = (outer.min.to_vec2() * scale).into();
        let content_size = (viewport.inner_rect?.size() * zoom).into();
        let outer_size = (outer.size() * scale).into();
        Some(Self {
            position,
            content_size,
            outer_size,
        })
        .filter(Self::valid)
    }

    fn valid(&self) -> bool {
        self.position.into_iter().all(f32::is_finite)
            && self
                .content_size
                .into_iter()
                .chain(self.outer_size)
                .all(|n| n.is_finite() && n > 0.0)
    }

    fn overlap(self, bounds: surface::Rect) -> f32 {
        let right = (self.position[0] + self.outer_size[0]).min((bounds.x + bounds.width) as f32);
        let bottom = (self.position[1] + self.outer_size[1]).min((bounds.y + bounds.height) as f32);
        let width = (right - self.position[0].max(bounds.x as f32)).max(0.0);
        let height = (bottom - self.position[1].max(bounds.y as f32)).max(0.0);
        width * height
    }

    fn fit_position(self, work: surface::Rect, outer_size: egui::Vec2) -> egui::Pos2 {
        let x = work.x as f32;
        let y = work.y as f32;
        let limit_x = x + (work.width as f32 - outer_size.x).max(0.0);
        let limit_y = y + (work.height as f32 - outer_size.y).max(0.0);
        egui::pos2(
            self.position[0].clamp(x, limit_x),
            self.position[1].clamp(y, limit_y),
        )
    }
}

fn target_display(saved: Option<Placement>) -> Option<surface::Display> {
    let overlap = |display: &surface::Display| saved.map_or(0.0, |p| p.overlap(display.bounds));
    surface::displays().into_iter().max_by(|left, right| {
        overlap(left)
            .total_cmp(&overlap(right))
            .then_with(|| left.primary.cmp(&right.primary))
    })
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct ViewportObservation {
    closed: bool,
    minimized: bool,
    native: bool,
    placement: Option<Placement>,
    scale: Option<f32>,
}

impl ViewportObservation {
    fn sample(ctx: &Context, class: egui::ViewportClass) -> Self {
        let zoom = ctx.zoom_factor();
        ctx.input(|input| {
            let viewport = input.viewport();
            Self {
                closed: viewport.close_requested(),
                minimized: viewport.minimized == Some(true),
                native: class == egui::ViewportClass::Deferred,
                placement: Placement::current(viewport, zoom),
                scale: viewport.native_pixels_per_point,
            }
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Pane {
    #[default]
    Overview,
    Trends,
    Subscriptions,
    System,
    Recap,
    Leaderboard,
    Plugin(DashboardPage),
}

impl Pane {
    /// Whether the page shows the chosen dates.
    fn dated(self) -> bool {
        !matches!(
            self,
            Self::Subscriptions | Self::System | Self::Recap | Self::Leaderboard
        )
    }
}

enum Frame {
    Overview(Box<OverviewFrame>),
    Trends(dashboard_trends::Frame),
    ScopedTrends(dashboard_trends::scoped::Frame),
    Subscriptions(Box<billing::Frame>),
    Recap(Result<recap::Frame, &'static str>),
    ModelIntelligence(model_intelligence::Frame),
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub(super) show_velocity: bool,
    pub(super) show_limits: bool,
    pub(super) highlight_low_limits: bool,
    #[serde(deserialize_with = "profile_json::read_known")]
    pub(super) preferred_limit_provider: Option<Provider>,
    pub(super) ribbon_grouping: dashboard_ribbon::RibbonGrouping,
    pub(super) activity_stage: Stage,
    pub(super) activity_metric: Option<Metric>,
    pub(super) flow: dashboard_flow::Settings,
    display_mode: dashboard_display_mode::Mode,
    background: Background,
    date_buttons: dashboard_dates::Choices,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            show_velocity: true,
            show_limits: true,
            highlight_low_limits: true,
            preferred_limit_provider: None,
            ribbon_grouping: dashboard_ribbon::RibbonGrouping::default(),
            activity_stage: Stage::default(),
            activity_metric: None,
            flow: dashboard_flow::Settings::default(),
            display_mode: dashboard_display_mode::Mode::default(),
            background: Background::default(),
            date_buttons: dashboard_dates::Choices::default(),
        }
    }
}

struct WindowContent {
    preferences: Preferences,
    /// The enabled limit providers, and whether the user ordered them.
    limit_order: (Vec<&'static Entry>, bool),
    settings_error: bool,
    settings_popup: settings_popup::View,
    refresh: footer::Refresh,
    caption: Option<dashboard_display_mode::Caption>,
    devices: devices::State,
    device_picker: Option<Picker>,
    reported_scope: Option<DeviceEvidence>,
    background: Option<dashboard_backdrop::Presentation>,
    pane: Pane,
    /// The pages of the running plugins.
    pages: Vec<DashboardPage>,
    /// The currency of the leaderboard while its view is turned on.
    leaderboard: Option<currency::Display>,
    period: Period,
    range_buttons: Vec<Period>,
    reported_ranges: Option<(Pane, Vec<Period>, Period, bool)>,
    reported_stage: Option<(Stage, Metric)>,
    reported_header: Option<(Pane, HeaderLayout)>,
    trends: dashboard_trends::View,
    overview: Overview,
    billing_view: billing::DashboardView,
    model_intelligence: model_intelligence::View,
    recap: recap::Page,
    system: system_monitor::Page,
    /// What the page of the monitor knows about the devices, while the monitor is on.
    machines: Option<system_monitor::Frame>,
    frame: Option<Frame>,
    observation: Option<ViewportObservation>,
    /// The shared style and the Dashboard's own style made from it.
    style: Option<[Arc<egui::Style>; 2]>,
}

impl WindowContent {
    fn sans(&mut self, ctx: &Context, shared: &Arc<egui::Style>) -> Arc<egui::Style> {
        match &self.style {
            Some([from, sans]) if Arc::ptr_eq(from, shared) => Arc::clone(sans),
            _ => {
                let sans = Arc::new(sans_style(ctx, shared));
                self.style = Some([Arc::clone(shared), Arc::clone(&sans)]);
                sans
            }
        }
    }

    fn new(preferences: Preferences, period: Period, range_buttons: Vec<Period>) -> Self {
        Self {
            preferences,
            limit_order: Default::default(),
            settings_error: false,
            settings_popup: settings_popup::View::default(),
            refresh: footer::Refresh::default(),
            caption: None,
            devices: devices::State::default(),
            device_picker: None,
            reported_scope: None,
            background: None,
            pane: Pane::Overview,
            pages: Vec::new(),
            leaderboard: None,
            period,
            range_buttons,
            reported_ranges: None,
            reported_stage: None,
            reported_header: None,
            trends: dashboard_trends::View::default(),
            overview: Overview::default(),
            billing_view: billing::DashboardView::default(),
            model_intelligence: model_intelligence::View::default(),
            recap: recap::Page::default(),
            system: system_monitor::Page::new(Monitor::default()),
            machines: None,
            frame: None,
            observation: None,
            style: None,
        }
    }

    fn set_period(&mut self, period: Period) {
        if self.period != period {
            self.overview.close_drawer();
            self.overview.close_flow();
            self.period = period;
            if matches!(self.frame, Some(Frame::Overview(_))) {
                self.frame = None;
            }
        }
    }

    fn clear_scope(&mut self) {
        if self.pane != Pane::Subscriptions {
            self.frame = None;
        }
        self.trends.scope_changed();
        self.overview = Overview::default();
        self.reported_scope = None;
    }
}

pub(super) struct Window {
    preferences_file: PathBuf,
    preferences: Preferences,
    main_ranges: dashboard_dates::Main,
    home_activity_metric: Metric,
    claude_source: claude_source::Source,
    file: PathBuf,
    saved: Option<Placement>,
    observed: Option<Placement>,
    restore_position: bool,
    save_after: Option<Instant>,
    builder: Option<ViewportBuilder>,
    minimized: bool,
    pub(super) period: Period,
    pane: Pane,
    trend_query: dashboard_trends::Query,
    pub(super) activity: ActivityView,
    activity_frame: Option<Arc<activity_stage::Frame>>,
    content: Arc<Mutex<WindowContent>>,
    sender: Sender<Action>,
    billing: Arc<Mutex<Billing>>,
    leaderboard: Arc<Mutex<Leaderboard>>,
    monitor: Monitor,
    demand: Option<DetailView>,
    revision: u64,
    work_demand: Option<crate::projects::ProjectRange>,
    work_revision: u64,
    work: Option<Arc<crate::usage::WorkReport>>,
    work_error: Option<&'static str>,
    models: Option<Arc<crate::usage::ModelTrends>>,
    recap: Option<Arc<crate::recap::Report>>,
    fetch_error: Option<&'static str>,
    benchmark_state: Option<(bool, bool)>,
    native_viewport: bool,
    display_native: dashboard_display_mode::Native,
    reported_display: Option<dashboard_display_mode::Presentation>,
    display_retry_until: Option<Instant>,
    background_native: dashboard_backdrop::Native,
    background_retry_until: Option<Instant>,
    hosted_devices: Option<HostedPublication>,
    /// Exists while the Hub in this app is still to say that it has something new.
    hub_watch: Weak<()>,
    /// The device ID of this computer on a Hub. An agent on it sends what the app shows as its own.
    pub(super) computer: String,
    hosted_history: Option<(String, Arc<crate::hub::history::dashboard::DeviceHistories>)>,
    local_trends: dashboard_trends::scoped::LocalDays,
    scoped_trends: Option<TrendCache>,
    scoped_report: Option<ScopedReport>,
    scoped_summary: Option<ScopedSummary>,
    scoped_rates: rates::Rates,
}

struct ScopedSummary {
    generation: u64,
    histories: Option<Arc<DeviceHistories>>,
    local: (DeviceUsage, Option<Arc<LifetimeDays>>),
    today: chrono::NaiveDate,
    expires: Option<chrono::DateTime<chrono::Utc>>,
    aliases: model_settings::Aliases,
    model: Option<String>,
    summary: Summary,
}

struct ScopedReport {
    generation: u64,
    period: Period,
    histories: Option<Arc<DeviceHistories>>,
    observed: chrono::DateTime<chrono::Utc>,
    expires: Option<chrono::DateTime<chrono::Utc>>,
    report: Option<Arc<DeviceReport>>,
}

struct TrendCache {
    source: Arc<DeviceHistories>,
    local: Option<Arc<TrendDays>>,
    generation: u64,
    today: chrono::NaiveDate,
    local_partial: bool,
    report: Option<RetainedTrends>,
    activity: Option<(model_settings::Aliases, Arc<activity_stage::Frame>)>,
}

impl Window {
    pub(super) fn load(
        root: &Path,
        claude_home: &Path,
        sender: Sender<Action>,
        billing: Arc<Mutex<Billing>>,
        leaderboard: Arc<Mutex<Leaderboard>>,
    ) -> Self {
        let preferences_file = root.join("dashboard-settings.json");
        let mut preferences =
            profile_json::read::<Preferences>(&preferences_file).unwrap_or_default();
        preferences.background = preferences.background.dashboard_choice();
        preferences.date_buttons.normalize();
        let main_ranges = dashboard_dates::Main::default();
        let range_buttons = preferences.date_buttons.order(&main_ranges);
        let period = main_ranges.select(&range_buttons, None);
        let file = root.join("dashboard-window.json");
        let saved = profile_json::read::<Placement>(&file)
            .ok()
            .filter(Placement::valid);
        Self {
            preferences_file,
            preferences,
            main_ranges,
            home_activity_metric: Metric::default(),
            claude_source: claude_source::Source::new(claude_home.to_owned()),
            file,
            saved,
            observed: saved,
            restore_position: false,
            save_after: None,
            builder: None,
            minimized: false,
            period,
            pane: Pane::Overview,
            trend_query: dashboard_trends::Query::default(),
            activity: ActivityView::default(),
            activity_frame: None,
            content: Arc::new(Mutex::new(WindowContent::new(
                preferences,
                period,
                range_buttons,
            ))),
            monitor: Monitor::default(),
            sender,
            billing,
            leaderboard,
            demand: None,
            revision: 0,
            work_demand: None,
            work_revision: 0,
            work: None,
            work_error: None,
            models: None,
            recap: None,
            fetch_error: None,
            benchmark_state: None,
            native_viewport: false,
            display_native: dashboard_display_mode::Native::default(),
            reported_display: None,
            display_retry_until: None,
            background_native: dashboard_backdrop::Native::default(),
            background_retry_until: None,
            hosted_devices: None,
            hub_watch: Weak::new(),
            computer: String::new(),
            hosted_history: None,
            local_trends: dashboard_trends::scoped::LocalDays::default(),
            scoped_trends: None,
            scoped_report: None,
            scoped_summary: None,
            scoped_rates: Default::default(),
        }
    }

    /// Shows the leaderboard among the tabs while its view is turned on.
    pub(super) fn offer_leaderboard(&mut self, ctx: &Context, currency: Option<currency::Display>) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.leaderboard == currency {
            return;
        }
        content.leaderboard = currency;
        drop(content);
        if currency.is_none() && self.pane == Pane::Leaderboard {
            self.set_pane(ctx, Pane::Overview);
        }
        if self.shown() {
            ctx.request_repaint_of(id());
        }
    }

    /// Takes the monitor that all windows share.
    pub(super) fn set_monitor(&mut self, monitor: Monitor) {
        let mut content = self.content.lock().expect("Dashboard content");
        content.system = system_monitor::Page::new(monitor.clone());
        drop(content);
        self.monitor = monitor;
    }

    /// Shows the monitor among the tabs while it is on, with what is known about the devices.
    pub(super) fn offer_system(&mut self, ctx: &Context, machines: Option<system_monitor::Frame>) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.machines == machines {
            return;
        }
        let ends = machines.is_none();
        content.machines = machines;
        drop(content);
        if ends && self.pane == Pane::System {
            self.set_pane(ctx, Pane::Overview);
        }
        if self.shown() {
            ctx.request_repaint_of(id());
        }
    }

    /// Opens the monitor at a metric of this computer, or at the list of all devices.
    pub(super) fn open_system(&mut self, ctx: &Context, metric: Option<system_monitor::Metric>) {
        self.select_device(ctx, 0);
        self.set_pane(ctx, Pane::System);
        let mut content = self.content.lock().expect("Dashboard content");
        content.system.focus(metric);
        ctx.request_repaint_of(id());
    }

    pub(super) fn showing_system(&self) -> bool {
        self.reading() && self.pane == Pane::System
    }

    /// The devices as they are, whichever of them are chosen.
    pub(super) fn devices(&self) -> DeviceState {
        let content = self.content.lock().expect("Dashboard content");
        content.devices.clone()
    }

    /// Tells the Refresh button in the header what became of a refresh.
    pub(super) fn refreshing(&self, ctx: &Context, change: impl FnOnce(&mut footer::Refresh)) {
        change(&mut self.content.lock().expect("Dashboard content").refresh);
        if self.shown() {
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn open(&mut self, ctx: &Context) {
        if self.shown() {
            ctx.send_viewport_cmd_to(id(), ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
        } else {
            install_sans(ctx);
            self.builder = Some(self.initial_builder(ctx));
            self.minimized = false;
            self.hosted_devices = None;
            self.restore_position = self.saved.is_some();
            self.pane = Pane::Overview;
            let range_buttons = self.preferences.date_buttons.order(&self.main_ranges);
            self.period = self.main_ranges.select(&range_buttons, None);
            self.trend_query = dashboard_trends::Query::default();
            let mut content = self.content.lock().expect("Dashboard content");
            *content = WindowContent::new(self.preferences, self.period, range_buttons);
            content.system = system_monitor::Page::new(self.monitor.clone());
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    pub(super) fn close(&mut self, ctx: &Context, benchmark: bool) {
        if self.shown() {
            if self.pane == Pane::Subscriptions {
                self.billing
                    .lock()
                    .expect("Billing")
                    .close_dialogs(ctx, id());
            }
            self.persist();
            self.display_native.clear();
            self.native_viewport = false;
            self.reported_display = None;
            self.display_retry_until = None;
            self.background_native = dashboard_backdrop::Native::default();
            self.background_retry_until = None;
            let mut content = self.content.lock().expect("Dashboard content");
            content.settings_popup = settings_popup::View::default();
            content.recap.rest();
            content.system.rest();
            content.recap.stop_video();
            content
                .frame
                .take_if(|frame| matches!(frame, Frame::Recap(_)));
            drop(content);
            self.builder = None;
            self.recap = None;
            self.hosted_history = None;
            self.scoped_trends = None;
            self.scoped_report = None;
            self.scoped_summary = None;
            self.scoped_rates = Default::default();
            self.local_trends = dashboard_trends::scoped::LocalDays::default();
            self.minimized = false;
            ctx.send_viewport_cmd_to(id(), ViewportCommand::Close);
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
            if benchmark && self.benchmark_state.take().is_some() {
                emit_benchmark(BenchmarkEvent::SeparateDashboard {
                    open: false,
                    minimized: false,
                    native: false,
                });
            }
        }
    }

    pub(super) fn shown(&self) -> bool {
        self.builder.is_some()
    }

    #[cfg(test)]
    pub(super) fn has_frame(&self) -> bool {
        self.content.lock().unwrap().frame.is_some()
    }

    /// Shows the user's models on the page of Model Intelligence.
    #[cfg(test)]
    pub(super) fn show_my_models(&self) {
        let mut content = self.content.lock().unwrap();
        content.model_intelligence.show_mine();
    }

    pub(super) fn reading(&self) -> bool {
        self.shown() && !self.minimized
    }

    pub(super) fn declare(&self, ctx: &Context, benchmark: bool) {
        let Some(builder) = self.builder.clone() else {
            return;
        };
        let content = Arc::clone(&self.content);
        let sender = self.sender.clone();
        let billing = Arc::clone(&self.billing);
        let leaderboard = Arc::clone(&self.leaderboard);
        let pointer_timing = self.display_native.pointer_timing();
        let home_activity_metric = self.home_activity_metric;
        let builder = super::launch::window(builder);
        ctx.show_viewport_deferred(id(), builder, move |ui, class| {
            let mut content = content.lock().expect("Dashboard content");
            let observation = ViewportObservation::sample(ui.ctx(), class);
            let ctx = ui.ctx().clone();
            let send = |action| {
                if sender.send(action).is_ok() {
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            };
            if content.observation != Some(observation) {
                content.observation = Some(observation);
                send(Action::ObserveDashboardWindow(observation));
            }
            if observation.closed || observation.minimized {
                content.recap.rest();
                content.system.rest();
                return;
            }
            content.recap.follow_video(ui);
            let pointer = if observation.native && ctx.current_pass_index() == 0 {
                ctx.input(|input| pointer_timing.take(input))
            } else {
                dashboard_display_mode::PointerFrame::default()
            };
            if let Some(zoom) = super::appearance::dashboard_zoom(&ctx) {
                send(Action::DashboardZoom(zoom));
            }
            let mut pane = content.pane;
            let mut period = content.period;
            let query = content.trends.query();
            let mut refresh = false;
            let mut open = None;
            let palette = Palette::workspace(ui);
            // Tooltips, menus and the drawer start from the style of the context.
            let shared = ctx.global_style();
            let sans = content.sans(&ctx, &shared);
            ui.set_style(Arc::clone(&sans));
            ctx.set_global_style(sans);
            egui::Frame::new()
                .fill(
                    palette.panel_fill(
                        content
                            .background
                            .map_or(255, |background| background.alpha()),
                    ),
                )
                .inner_margin(egui::Margin::symmetric(22, 9))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    palette.workspace_style(ui, false);
                    // The recap's picture lies behind the header too.
                    let back = ui.painter().add(egui::Shape::Noop);
                    refresh =
                        header::draw(ui, &mut content, &mut pane, &mut period, &send, benchmark);
                    if content.settings_error {
                        ui.small(desktop_locale::text(ui, Text::DashboardSettingsSaveFailed));
                    }
                    ui.add_space(10.0);
                    let activity_metric = content
                        .preferences
                        .activity_metric
                        .unwrap_or(home_activity_metric);
                    if benchmark {
                        let selected_stage = (content.preferences.activity_stage, activity_metric);
                        if pane == Pane::Overview && content.reported_stage != Some(selected_stage)
                        {
                            emit_benchmark(BenchmarkEvent::DashboardStageSelection {
                                stage: selected_stage.0,
                                metric: selected_stage.1,
                            });
                            content.reported_stage = Some(selected_stage);
                        }
                        let order = if pane.dated() {
                            content.range_buttons.clone()
                        } else {
                            Vec::new()
                        };
                        let state = (
                            pane,
                            order,
                            period,
                            content.preferences.date_buttons.follow_main,
                        );
                        if content.reported_ranges.as_ref() != Some(&state) {
                            emit_benchmark(BenchmarkEvent::DashboardPeriodButtons {
                                pane,
                                order: state.1.clone(),
                                active: period,
                                follow_main: state.3,
                            });
                            content.reported_ranges = Some(state);
                        }
                    }
                    let preferences = Preferences {
                        activity_metric: Some(activity_metric),
                        ..content.preferences
                    };
                    let scoped = content.devices.scoped();
                    let currency = content.leaderboard;
                    let WindowContent {
                        frame,
                        overview,
                        trends,
                        billing_view,
                        model_intelligence: models,
                        recap,
                        system,
                        machines,
                        period: previous_period,
                        devices,
                        ..
                    } = &mut *content;
                    match pane {
                        Pane::Overview => {
                            if period == *previous_period
                                && let Some(Frame::Overview(frame)) = frame
                            {
                                open =
                                    frame.draw(ui, overview, benchmark, Some(preferences), pointer);
                            } else {
                                ui.small(desktop_locale::text(ui, Text::CollectingUsage));
                            }
                        }
                        Pane::Trends => match frame {
                            Some(Frame::ScopedTrends(frame)) if scoped => {
                                trends.draw_scoped(ui, frame, benchmark)
                            }
                            Some(Frame::Trends(frame)) if !scoped => {
                                trends.draw(ui, Some(frame), benchmark)
                            }
                            _ => trends.draw(ui, None, benchmark),
                        },
                        Pane::Subscriptions => {
                            if let Some(Frame::Subscriptions(frame)) = frame {
                                egui::ScrollArea::vertical()
                                    .id_salt("dashboard-billing")
                                    .show(ui, |ui| {
                                        billing.lock().expect("Billing").dashboard(
                                            ui,
                                            **frame,
                                            billing_view,
                                            benchmark,
                                        );
                                    });
                            } else {
                                ui.small(desktop_locale::phrase(ui, "Reading subscriptions…"));
                            }
                        }
                        Pane::Recap => match frame {
                            Some(Frame::Recap(Ok(frame))) => recap.show(ui, frame, back),
                            Some(Frame::Recap(Err(error))) => {
                                ui.small(desktop_locale::phrase(ui, error));
                            }
                            _ => {
                                ui.small(desktop_locale::text(ui, Text::CollectingUsage));
                            }
                        },
                        Pane::System => {
                            if let Some(machines) = machines {
                                system.show(ui, machines);
                            }
                        }
                        Pane::Leaderboard => {
                            let mut page = leaderboard.lock().expect("Leaderboard");
                            if refresh {
                                page.refresh();
                            }
                            if let Some(currency) = currency {
                                page.dashboard(ui, currency);
                            }
                        }
                        Pane::Plugin(DashboardPage::ModelIntelligence) => {
                            let frame = match frame {
                                Some(Frame::ModelIntelligence(frame)) => Some(&*frame),
                                _ => None,
                            };
                            let asked = (period, devices.generation());
                            model_intelligence::draw(ui, frame, models, asked);
                        }
                    }
                });
            ctx.set_global_style(shared);
            if pane != content.pane {
                if content.pane == Pane::Subscriptions {
                    billing.lock().expect("Billing").close_dialogs(&ctx, id());
                }
                content.overview.close_activity();
                content.trends.close_day();
                content.overview.close_drawer();
                content.overview.close_flow();
                content.recap.rest();
                content.system.rest();
                content.pane = pane;
                content.frame = None;
                send(Action::DashboardWindowTab(pane));
            }
            if period != content.period {
                content.set_period(period);
                send(Action::DashboardWindowRange(period));
            }
            if content.trends.query() != query {
                content.frame = None;
                send(Action::DashboardWindowTrends(content.trends.query()));
            }
            if refresh {
                send(Action::Refresh);
            }
            if let Some(open) = open {
                send(Action::NavigateFromDashboardWindow(open));
            }
            let (stage, metric) = content.overview.activity_request();
            if let Some(stage) = stage {
                send(Action::DashboardActivityStage(stage));
            }
            if let Some(metric) = metric {
                send(Action::DashboardActivityMetric(metric));
            }
            if content.overview.switches_rate_unit() {
                send(Action::SwitchRateUnit);
            }
        });
    }

    pub(super) fn shows_activity(&self) -> bool {
        self.local_overview_period().is_some() && self.preferences.activity_stage.is_activity()
    }

    pub(super) fn overview_activity_selected(&self) -> bool {
        self.overview_period().is_some() && self.preferences.activity_stage.is_activity()
    }

    pub(super) fn needs_flow_rate(&self) -> bool {
        self.local_accounting_period()
            .is_some_and(dashboard_flow::shows_current_activity)
            && self.preferences.activity_stage == Stage::Flow
    }

    pub(super) fn benchmark_settings_page(&self, ctx: &Context, page: Option<SettingsPage>) {
        self.content
            .lock()
            .expect("Dashboard content")
            .settings_popup =
            page.map_or_else(settings_popup::View::default, settings_popup::View::new);
        ctx.request_repaint_of(id());
    }

    pub(super) fn set_flow_animation(
        &mut self,
        ctx: &Context,
        animation: dashboard_flow::Animation,
    ) {
        if self.preferences.flow.animation != animation {
            let mut pending = self.preferences;
            pending.flow.animation = animation;
            self.save_preferences(ctx, pending);
        }
    }

    pub(super) fn set_flow_hover(&mut self, ctx: &Context, enabled: bool) {
        if self.preferences.flow.hover_details != enabled {
            let mut pending = self.preferences;
            pending.flow.hover_details = enabled;
            self.save_preferences(ctx, pending);
        }
    }

    pub(super) fn activity_frame_needed(&self, today: chrono::NaiveDate) -> bool {
        self.shows_activity()
            && self
                .activity_frame
                .as_ref()
                .is_none_or(|frame| frame.date() != today)
    }

    pub(super) fn activity_frame(&self) -> Option<Arc<activity_stage::Frame>> {
        self.activity_frame
            .clone()
            .filter(|_| self.shows_activity())
    }

    pub(super) fn set_activity_frame(&mut self, frame: activity_stage::Frame) {
        self.activity_frame = Some(Arc::new(frame));
    }

    pub(super) fn invalidate_activity_frame(&mut self) {
        self.activity_frame = None;
    }

    pub(super) fn set_activity_stage(&mut self, ctx: &Context, stage: Stage) {
        let previous = self.preferences.activity_stage;
        if previous != stage {
            self.save_preferences(
                ctx,
                Preferences {
                    activity_stage: stage,
                    ..self.preferences
                },
            );
            if !previous.is_activity() || !stage.is_activity() {
                self.invalidate_activity_frame();
            }
            self.content
                .lock()
                .expect("Dashboard content")
                .overview
                .close_activity();
        }
    }

    pub(super) fn set_activity_metric(&mut self, ctx: &Context, metric: Metric) {
        if self
            .preferences
            .activity_metric
            .unwrap_or(self.home_activity_metric)
            != metric
        {
            self.save_preferences(
                ctx,
                Preferences {
                    activity_metric: Some(metric),
                    ..self.preferences
                },
            );
        }
    }

    pub(super) fn sync_home_activity_metric(&mut self, ctx: &Context, metric: Metric) {
        if self.home_activity_metric != metric {
            self.home_activity_metric = metric;
            if self.shown() && self.preferences.activity_metric.is_none() {
                ctx.request_repaint_of(id());
            }
        }
    }

    pub(super) fn activity_pick(&mut self, ctx: &Context, day: Option<chrono::NaiveDate>) {
        self.content
            .lock()
            .expect("Dashboard content")
            .overview
            .pick_activity(day);
        ctx.request_repaint_of(id());
    }

    pub(super) fn skyline_command(
        &mut self,
        ctx: &Context,
        command: activity_stage::skyline::Control,
    ) {
        self.content
            .lock()
            .expect("Dashboard content")
            .overview
            .skyline_command(command);
        ctx.request_repaint_of(id());
    }

    pub(super) fn show_velocity(&self) -> bool {
        self.preferences.show_velocity && self.local_accounting_period().is_some()
    }

    pub(super) fn show_limits(&self) -> bool {
        self.preferences.show_limits && self.local_accounting_period().is_some()
    }

    pub(super) fn repaint(&self, ctx: &Context) {
        if self.reading() {
            ctx.request_repaint_of(id());
        }
    }

    /// `wanted` keeps the local reading going for a desktop surface.
    pub(super) fn sync_claude_limits(
        &mut self,
        ctx: &Context,
        enabled: bool,
        wanted: bool,
    ) -> Option<DashboardQuota> {
        let active = enabled && (wanted || self.show_limits());
        self.claude_source.sync(ctx, active)
    }

    /// What an older profile put first.
    pub(super) fn preferred_limits(&self) -> Option<&'static str> {
        self.preferences.preferred_limit_provider.map(Provider::id)
    }

    /// The order the settings popup shows.
    pub(super) fn set_limit_order(&self, ctx: &Context, providers: &Providers) {
        if !self.shown() {
            return;
        }
        let ordered = providers.is_ordered(Place::Dashboard);
        let order = (providers.shown_in(Place::Dashboard), ordered);
        let mut content = self.content.lock().expect("Dashboard content");
        if content.limit_order != order {
            content.limit_order = order;
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn set_show_limits(&mut self, ctx: &Context, enabled: bool) {
        if self.preferences.show_limits != enabled {
            self.save_preferences(
                ctx,
                Preferences {
                    show_limits: enabled,
                    ..self.preferences
                },
            );
        }
    }

    pub(super) fn set_highlight_limits(&mut self, ctx: &Context, enabled: bool) {
        if self.preferences.highlight_low_limits != enabled {
            self.save_preferences(
                ctx,
                Preferences {
                    highlight_low_limits: enabled,
                    ..self.preferences
                },
            );
        }
    }

    pub(super) fn set_show_velocity(&mut self, ctx: &Context, enabled: bool) {
        self.save_preferences(
            ctx,
            Preferences {
                show_velocity: enabled,
                ..self.preferences
            },
        );
    }

    pub(super) fn set_ribbon_grouping(
        &mut self,
        ctx: &Context,
        grouping: dashboard_ribbon::RibbonGrouping,
    ) {
        self.save_preferences(
            ctx,
            Preferences {
                ribbon_grouping: grouping,
                ..self.preferences
            },
        );
    }

    pub(super) fn set_follow_main(&mut self, ctx: &Context, follow: bool) {
        let mut pending = self.preferences;
        if pending.date_buttons.follow_main != follow {
            pending.date_buttons.follow_main = follow;
            self.save_preferences(ctx, pending);
        }
    }

    pub(super) fn toggle_range(&mut self, ctx: &Context, period: Period) {
        let mut pending = self.preferences;
        if pending.date_buttons.toggle(period) {
            self.save_preferences(ctx, pending);
        }
    }

    pub(super) fn sync_main_ranges(
        &mut self,
        ctx: &Context,
        order: &[Period],
        middle: Period,
        default: Period,
    ) {
        if self.main_ranges.update(order, middle, default) {
            self.sync_range_buttons(ctx);
        }
    }

    fn save_preferences(&mut self, ctx: &Context, pending: Preferences) {
        let saved = profile_json::write(&self.preferences_file, &pending).is_ok();
        if saved {
            self.preferences = pending;
        }
        {
            let mut content = self.content.lock().expect("Dashboard content");
            content.settings_error = !saved;
            content.preferences = self.preferences;
        }
        self.sync_range_buttons(ctx);
    }

    pub(super) fn set_display_mode(&mut self, ctx: &Context, mode: dashboard_display_mode::Mode) {
        if self.preferences.display_mode != mode {
            let preferences = Preferences {
                display_mode: mode,
                ..self.preferences
            };
            self.save_preferences(ctx, preferences);
            if self.preferences.display_mode == mode {
                self.builder = self.builder.take().map(|builder| mode.apply(builder));
                self.reported_display = None;
                self.display_retry_until = Some(Instant::now() + Duration::from_secs(1));
                if self.shown() {
                    ctx.send_viewport_cmd_to(
                        id(),
                        ViewportCommand::EnableButtons {
                            close: true,
                            minimized: true,
                            maximize: mode.can_maximize(),
                        },
                    );
                }
            }
        }
    }

    pub(super) fn set_background(&mut self, ctx: &Context, background: Background) {
        let background = background.dashboard_choice();
        if self.preferences.background != background {
            self.save_preferences(
                ctx,
                Preferences {
                    background,
                    ..self.preferences
                },
            );
            if self.preferences.background == background {
                self.background_retry_until = Some(Instant::now() + Duration::from_secs(2));
            }
        }
    }

    fn sync_range_buttons(&mut self, ctx: &Context) {
        let order = self.preferences.date_buttons.order(&self.main_ranges);
        self.period = self.main_ranges.select(&order, Some(self.period));
        let mut content = self.content.lock().expect("Dashboard content");
        content.range_buttons = order;
        content.set_period(self.period);
        if self.shown() {
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn set_period(&mut self, ctx: &Context, period: Period) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.range_buttons.contains(&period) {
            self.period = period;
        }
        content.set_period(self.period);
        if self.shown() {
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn set_pane(&mut self, ctx: &Context, pane: Pane) {
        if self.pane == Pane::Subscriptions && pane != self.pane {
            self.billing
                .lock()
                .expect("Billing")
                .close_dialogs(ctx, id());
        }
        let mut content = self.content.lock().expect("Dashboard content");
        // The plugin of a page can end before the window hears that its tab was chosen.
        let pane = match pane {
            Pane::Plugin(page) if !content.pages.contains(&page) => Pane::Overview,
            Pane::System if content.machines.is_none() => Pane::Overview,
            pane => pane,
        };
        self.pane = pane;
        if content.pane != pane {
            content.recap.rest();
            content.system.rest();
            content.pane = pane;
            content.frame = None;
        }
    }

    /// Opens the recap and plays the default year from its beginning.
    pub(super) fn play_recap(&mut self, ctx: &Context) {
        self.set_pane(ctx, Pane::Recap);
        let mut content = self.content.lock().expect("Dashboard content");
        content.recap.play_from_start();
        ctx.request_repaint_of(id());
    }

    /// Shows the pages of the running plugins. A page that ends leaves nothing behind.
    pub(super) fn sync_pages(&mut self, ctx: &Context, pages: Vec<DashboardPage>) {
        if !self.shown() {
            return;
        }
        let ended = matches!(self.pane, Pane::Plugin(page) if !pages.contains(&page));
        {
            let mut content = self.content.lock().expect("Dashboard content");
            if content.pages == pages {
                return;
            }
            content.pages = pages;
        }
        if ended {
            self.set_pane(ctx, Pane::Overview);
        }
        ctx.request_repaint_of(id());
    }

    /// Forgets what the page of Model Intelligence may not show now, also while the window is
    /// closed or minimized. Without `usage` that is only what the user's models used.
    pub(super) fn limit_models(&self, running: bool, usage: bool) {
        let mut content = self.content.lock().expect("Dashboard content");
        let content = &mut *content;
        if !running {
            content.model_intelligence = model_intelligence::View::default();
        } else if !usage {
            content.model_intelligence.forget_usage();
        }
        if let Some(Frame::ModelIntelligence(frame)) = &mut content.frame {
            if !running {
                content.frame = None;
            } else if !usage {
                frame.usage = None;
            }
        }
    }

    pub(super) fn set_trends(&mut self, query: dashboard_trends::Query) {
        self.trend_query = query;
        let mut content = self.content.lock().expect("Dashboard content");
        if content.trends.query() != query {
            content.trends.set_query(query);
            content.frame = None;
        }
    }

    pub(super) fn apply_benchmark_controls(
        &mut self,
        ctx: &Context,
        controls: dashboard_trends::BenchmarkControls,
    ) {
        self.set_pane(ctx, Pane::Trends);
        self.trend_query = controls.query;
        let mut content = self.content.lock().expect("Dashboard content");
        let previous = content.trends.query();
        content.trends.apply_benchmark_controls(controls);
        if previous != self.trend_query {
            content.frame = None;
        }
    }

    pub(super) fn overview_period(&self) -> Option<Period> {
        (self.reading() && self.pane == Pane::Overview).then_some(self.period)
    }

    pub(super) fn local_overview_period(&self) -> Option<Period> {
        self.overview_period().filter(|_| {
            !self
                .content
                .lock()
                .expect("Dashboard content")
                .devices
                .scoped()
        })
    }

    pub(super) fn local_accounting_period(&self) -> Option<Period> {
        self.overview_period().filter(|_| {
            let content = self.content.lock().expect("Dashboard content");
            !content.devices.scoped() || content.devices.local_usage()
        })
    }

    pub(super) fn dashboard_hosted_history(
        &mut self,
    ) -> Option<Arc<crate::hub::history::dashboard::DeviceHistories>> {
        let published = self
            .hosted_devices
            .as_ref()
            .and_then(|hosted| hosted.published.as_ref())?;
        let revision = published.devices["deviceHistoryRevision"].as_str()?;
        if self
            .hosted_history
            .as_ref()
            .is_none_or(|(cached, _)| cached != revision)
        {
            self.hosted_history =
                crate::hub::history::dashboard::DeviceHistories::read(&published.devices)
                    .map(|history| (revision.to_owned(), Arc::new(history)));
        }
        self.hosted_history
            .as_ref()
            .map(|(_, ready)| Arc::clone(ready))
    }

    /// The devices of the Hub on this computer, read again once it has something new, but at most
    /// once a second.
    pub(super) fn hub_devices(&mut self, ctx: &Context, hub: &crate::hub::Hub) -> DeviceFeed {
        let now = Instant::now();
        let held = self.hosted_devices.as_ref();
        let wait = held.and_then(|held| held.next_refresh.checked_duration_since(now));
        if self.hub_watch.strong_count() == 0 {
            if let Some(wait) = wait.filter(|wait| !wait.is_zero()) {
                ctx.request_repaint_after(wait);
            } else {
                let (watch, ctx) = (Arc::new(()), ctx.clone());
                self.hub_watch = Arc::downgrade(&watch);
                hub.on_change(move || {
                    drop(watch);
                    ctx.request_repaint_of(ViewportId::ROOT);
                });
            }
        }
        self.hosted_feed(now, chrono::Utc::now(), || hub.dashboard_inventory())
    }

    fn hosted_feed(
        &mut self,
        now: Instant,
        observed_at: chrono::DateTime<chrono::Utc>,
        fetch: impl FnOnce() -> Option<Arc<crate::hub::Published>>,
    ) -> DeviceFeed {
        if let Some(hosted) = &self.hosted_devices
            && now < hosted.next_refresh
        {
            return hosted.feed.clone();
        }
        let published = fetch();
        let mut devices = published.as_ref().map_or_else(Vec::new, |published| {
            crate::hub::DeviceSummary::read(&published.stats["devices"], observed_at)
        });
        devices.retain(|device| device.id != self.computer);
        if published.is_none() {
            self.hosted_history = None;
        }
        let feed = DeviceFeed {
            source: DeviceSource::Hosted,
            local_id: Some(crate::hub::LOCAL_DEVICE_ID.into()),
            devices: devices.into(),
            published_at: published
                .as_ref()
                .and_then(|frame| frame.stats["updatedAt"].as_str()?.parse().ok()),
            ready: true,
        };
        self.hosted_devices = Some(HostedPublication {
            next_refresh: now + Duration::from_secs(1),
            feed: feed.clone(),
            published,
        });
        feed
    }

    pub(super) fn trend_query(&self) -> Option<dashboard_trends::Query> {
        (self.reading() && self.pane == Pane::Trends).then_some(self.trend_query)
    }

    /// What the recap of this computer tells about, while its page is open.
    pub(super) fn recap_report(&self) -> Option<Result<&Arc<crate::recap::Report>, &'static str>> {
        self.recap.as_ref().map(Ok).or(self.fetch_error.map(Err))
    }

    pub(super) fn showing_recap(&self) -> bool {
        self.reading() && self.pane == Pane::Recap
    }

    pub(super) fn publish_recap(
        &self,
        ctx: &Context,
        frame: Option<Result<recap::Frame, &'static str>>,
    ) {
        let mut content = self.content.lock().expect("Dashboard content");
        let shown = match &content.frame {
            Some(Frame::Recap(shown)) => Some(shown),
            _ => None,
        };
        if content.pane == Pane::Recap && shown != frame.as_ref() {
            content.frame = frame.map(Frame::Recap);
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn sync_devices(
        &mut self,
        ctx: &Context,
        feed: Option<DeviceFeed>,
        hosted: Option<&crate::hub::Hub>,
    ) {
        if !self.reading() {
            return;
        }
        let feed = if feed.is_some() || hosted.is_none() {
            self.hosted_devices = None;
            feed
        } else {
            hosted.map(|hub| self.hub_devices(ctx, hub))
        };
        if let Some(feed) = feed.as_ref().filter(|feed| feed.ready) {
            let now = chrono::Utc::now();
            if let Some(wait) = feed
                .devices
                .iter()
                .filter_map(|device| device.next_accounting_expiry(now))
                .min()
                .and_then(|end| (end - now).to_std().ok())
            {
                ctx.request_repaint_after(wait);
                ctx.request_repaint_after_for(wait, id());
            }
        }
        let mut content = self.content.lock().expect("Dashboard content");
        let generation = content.devices.generation();
        if content.devices.sync(feed) {
            content.clear_scope();
        }
        self.scoped_rates.sync_source(content.devices.rate_source());
        if generation != content.devices.generation() {
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn select_device(&mut self, ctx: &Context, index: usize) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.devices.select(index) {
            content.clear_scope();
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    /// Shows only this device, or only this computer.
    pub(super) fn show_device(&mut self, ctx: &Context, id: Option<&str>) {
        let index = {
            let content = self.content.lock().expect("Dashboard content");
            content.devices.place(id)
        };
        if let Some(index) = index {
            self.select_device(ctx, index);
        }
    }

    pub(super) fn device_scope(&self) -> Option<devices::State> {
        let content = self.content.lock().expect("Dashboard content");
        content.devices.scoped().then(|| content.devices.clone())
    }

    pub(super) fn local_device_scope(&self) -> Option<devices::State> {
        let content = self.content.lock().expect("Dashboard content");
        (content.devices.mode() == DeviceMode::Local).then(|| content.devices.clone())
    }

    pub(super) fn scoped_rates(
        &mut self,
        scope: &DeviceState,
        local: crate::live_rate::Velocity,
        wall: chrono::DateTime<chrono::Utc>,
        now: Instant,
    ) -> ScopedRates {
        self.scoped_rates.observe(scope, local, wall, now)
    }

    pub(super) fn scoped_peer_report(
        &mut self,
        scope: &devices::State,
        period: Period,
        histories: Option<&Arc<DeviceHistories>>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Option<Arc<DeviceReport>> {
        let histories = period.derived().and(histories);
        let generation = scope.generation();
        let matches = |cached: &ScopedReport| {
            cached.generation == generation
                && cached.period == period
                && cached.histories.as_ref().map(Arc::as_ptr) == histories.map(Arc::as_ptr)
                && now >= cached.observed
                && cached.expires.is_none_or(|end| now < end)
        };
        if !self.scoped_report.as_ref().is_some_and(matches) {
            let expiry = if period.derived().is_some() {
                histories.and_then(|histories| scope.next_history_day(histories, now))
            } else {
                scope
                    .peers()
                    .filter_map(|peer| peer.next_accounting_expiry(now))
                    .min()
            };
            self.scoped_report = Some(ScopedReport {
                generation,
                period,
                histories: histories.cloned(),
                observed: now,
                expires: expiry,
                report: scope
                    .peer_report(period, histories.map(Arc::as_ref), now)
                    .map(Arc::new),
            });
        }
        self.scoped_report.as_ref()?.report.clone()
    }

    pub(super) fn prepare_scoped_summary(
        &mut self,
        scope: &DeviceState,
        histories: Option<Arc<DeviceHistories>>,
        local: (DeviceUsage, Option<Arc<LifetimeDays>>),
        now: chrono::DateTime<chrono::Utc>,
        aliases: &model_settings::Aliases,
        model: Option<String>,
    ) -> Summary {
        let today = now.with_timezone(&chrono::Local).date_naive();
        let generation = scope.generation();
        let same = |cached: &ScopedSummary| {
            cached.generation == generation
                && cached.histories.as_ref().map(Arc::as_ptr) == histories.as_ref().map(Arc::as_ptr)
                && cached.local.0 == local.0
                && cached.local.1.as_ref().map(Arc::as_ptr) == local.1.as_ref().map(Arc::as_ptr)
                && cached.today == today
                && cached.expires.is_none_or(|end| now < end)
                && cached.aliases == *aliases
                && cached.model == model
        };
        if let Some(cached) = self.scoped_summary.as_ref().filter(|cached| same(cached)) {
            return cached.summary.clone();
        }
        let usage = scope.usage_with_history(Period::AllTime, local.0, histories.as_deref(), now);
        let dates = histories
            .as_deref()
            .and_then(|history| scope.lifetime_days(history, local.1.as_deref(), today, now));
        let own = || {
            let model = scope.lifetime_model(histories.as_deref()?, now)?;
            Some(model_settings::label(aliases, model).to_owned())
        };
        let summary = Summary::scoped(usage, dates, model.clone().or_else(own));
        let expires = histories
            .as_deref()
            .and_then(|history| scope.next_history_day(history, now));
        self.scoped_summary = Some(ScopedSummary {
            generation,
            histories,
            local,
            today,
            expires,
            aliases: aliases.clone(),
            model,
            summary: summary.clone(),
        });
        summary
    }

    /// Whether the usage of every device is chosen.
    pub(super) fn every_device(&self) -> bool {
        let content = self.content.lock().expect("Dashboard content");
        content.devices.mode() == DeviceMode::All
    }

    pub(super) fn publish_device_picker(&self, ctx: &Context, picker: Picker) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.pane == Pane::Overview
            && content.period == picker.period
            && content.devices.generation() == picker.generation
            && content.device_picker.as_ref() != Some(&picker)
        {
            content.device_picker = Some(picker);
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn publish_device_usage(
        &self,
        ctx: &Context,
        scope: &devices::State,
        period: Period,
        (usage, frame): (DeviceUsage, OverviewFrame),
        benchmark: bool,
    ) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.pane != Pane::Overview
            || content.period != period
            || content.devices.generation() != scope.generation()
        {
            return;
        }
        let evidence = scope.evidence(period, &usage);
        if !matches!(&content.frame, Some(Frame::Overview(stored)) if **stored == frame) {
            content.frame = Some(Frame::Overview(Box::new(frame)));
            ctx.request_repaint_of(id());
        }
        if benchmark && content.reported_scope != Some(evidence) {
            content.reported_scope = Some(evidence);
            emit_benchmark(BenchmarkEvent::DashboardDeviceScope { evidence });
        }
    }

    pub(super) fn publish_overview(&self, ctx: &Context, frame: OverviewFrame) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.pane == Pane::Overview
            && content.period == self.period
            && !content.devices.scoped()
            && !matches!(&content.frame, Some(Frame::Overview(stored)) if **stored == frame)
        {
            content.frame = Some(Frame::Overview(Box::new(frame)));
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn publish_trends(&self, ctx: &Context, frame: dashboard_trends::Frame) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.pane == Pane::Trends
            && content.trends.query() == frame.query
            && !content.devices.scoped()
            && !matches!(&content.frame, Some(Frame::Trends(stored)) if *stored == frame)
        {
            content.frame = Some(Frame::Trends(frame));
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn prepare_scoped_trends(
        &mut self,
        scope: &devices::State,
        source: Option<Arc<DeviceHistories>>,
        today: chrono::NaiveDate,
    ) -> Option<RetainedTrends> {
        let Some(source) = source else {
            self.scoped_trends = None;
            return None;
        };
        let local = if scope.local_usage() {
            self.local_trends
                .report(self.activity.retained_history(today), self.models.as_ref())
        } else {
            None
        };
        let local_partial = scope.local_usage() && self.activity.trend_status(today).is_some();
        let generation = scope.generation();
        if self.scoped_trends.as_ref().is_none_or(|cache| {
            !Arc::ptr_eq(&source, &cache.source)
                || generation != cache.generation
                || today != cache.today
                || local_partial != cache.local_partial
                || match (&local, &cache.local) {
                    (Some(local), Some(old)) => !Arc::ptr_eq(local, old),
                    (None, None) => false,
                    _ => true,
                }
        }) {
            let report =
                scope
                    .retained_trends(&source, local.as_deref(), today)
                    .map(|mut report| {
                        report.partial |= local_partial;
                        report
                    });
            self.scoped_trends = Some(TrendCache {
                source,
                local,
                generation,
                today,
                local_partial,
                report,
                activity: None,
            });
        }
        self.scoped_trends
            .as_ref()
            .and_then(|cache| cache.report.clone())
    }

    pub(super) fn prepare_device_activity(
        &mut self,
        scope: &DeviceState,
        source: Option<Arc<DeviceHistories>>,
        today: chrono::NaiveDate,
        aliases: &model_settings::Aliases,
    ) -> Option<Arc<activity_stage::Frame>> {
        let report = self.prepare_scoped_trends(scope, source, today)?;
        let cache = self.scoped_trends.as_mut()?;
        if let Some((_, frame)) = cache.activity.as_ref().filter(|(old, _)| old == aliases) {
            return Some(Arc::clone(frame));
        }
        let frame = Arc::new(activity_stage::Frame::from_devices(today, &report, aliases));
        cache.activity = Some((aliases.clone(), Arc::clone(&frame)));
        Some(frame)
    }

    pub(super) fn publish_scoped_trends(
        &self,
        ctx: &Context,
        scope: &devices::State,
        frame: dashboard_trends::scoped::Frame,
    ) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.pane == Pane::Trends
            && content.devices.generation() == scope.generation()
            && !matches!(&content.frame, Some(Frame::ScopedTrends(stored)) if *stored == frame)
        {
            content.frame = Some(Frame::ScopedTrends(frame));
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn showing_subscriptions(&self) -> bool {
        self.reading() && self.pane == Pane::Subscriptions
    }

    /// The page of a plugin while someone can see it.
    pub(super) fn plugin_page(&self) -> Option<DashboardPage> {
        match self.pane {
            Pane::Plugin(page) if self.reading() => Some(page),
            _ => None,
        }
    }

    /// The period and the generation of the devices that the page of Model Intelligence shows
    /// the user's models for.
    pub(super) fn models_request(&self) -> Option<(Period, u64)> {
        self.plugin_page()
            .filter(|page| *page == DashboardPage::ModelIntelligence)?;
        let content = self.content.lock().expect("Dashboard content");
        let generation = content.devices.generation();
        let mine = content.model_intelligence.mine();
        mine.then_some((self.period, generation))
    }

    pub(super) fn publish_model_intelligence(
        &self,
        ctx: &Context,
        frame: model_intelligence::Frame,
    ) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.pane == Pane::Plugin(DashboardPage::ModelIntelligence)
            && !matches!(&content.frame, Some(Frame::ModelIntelligence(current)) if *current == frame)
        {
            content.frame = Some(Frame::ModelIntelligence(frame));
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn calendar_control(
        &mut self,
        ctx: &Context,
        today: chrono::NaiveDate,
        control: billing_calendar::Control,
    ) {
        let mut content = self.content.lock().expect("Dashboard content");
        content.billing_view.calendar.apply(today, control);
        if self.shown() {
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn billing_chart_control(
        &mut self,
        ctx: &Context,
        control: billing_history::Control,
    ) {
        let mut content = self.content.lock().expect("Dashboard content");
        content.billing_view.history.apply(control);
        if self.shown() {
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn publish_subscriptions(&self, ctx: &Context, frame: billing::Frame) {
        let mut content = self.content.lock().expect("Dashboard content");
        if content.pane == Pane::Subscriptions
            && !matches!(&content.frame, Some(Frame::Subscriptions(current)) if **current == frame)
        {
            content.frame = Some(Frame::Subscriptions(Box::new(frame)));
            ctx.request_repaint_of(id());
        }
    }

    fn initial_builder(&self, ctx: &Context) -> ViewportBuilder {
        let zoom = ctx.zoom_factor();
        let available = target_display(self.saved)
            .and_then(|display| {
                surface::display_scale(&display).map(|scale| {
                    let size = egui::vec2(display.work.width as f32, display.work.height as f32);
                    egui::vec2(size.x / scale.x, size.y / scale.y) / zoom
                })
            })
            .or_else(|| ctx.input(|input| input.viewport().monitor_size))
            .map(|size| size.max(egui::vec2(1.0, 1.0)));
        let mut size = egui::Vec2::from(self.saved.map_or(DEFAULT_SIZE, |p| p.content_size)) / zoom;
        let mut minimum = egui::Vec2::from(MINIMUM_SIZE) / zoom;
        if let Some(available) = available {
            minimum = minimum.min(available);
            size = size.min(available);
        }
        self.preferences.display_mode.apply(
            ViewportBuilder::default()
                .with_title(dashboard_display_mode::TITLE)
                .with_taskbar(true)
                .with_transparent(true)
                .with_maximize_button(self.preferences.display_mode.can_maximize())
                .with_min_inner_size(minimum)
                .with_inner_size(size.max(minimum)),
        )
    }

    pub(super) fn sync_native_state(&mut self, ctx: &Context, benchmark: bool) {
        if !self.shown() {
            return;
        }
        let state = ctx.input(|input| {
            input
                .raw
                .viewports
                .get(&id())
                .map(|viewport| (viewport.close_requested(), viewport.minimized))
        });
        match state {
            Some((true, _)) => self.close(ctx, benchmark),
            Some((false, Some(minimized))) => {
                self.minimized = minimized;
                if benchmark
                    && let Some((previous, native)) = self.benchmark_state
                    && previous != minimized
                {
                    self.report_state(minimized, native);
                }
            }
            _ => (),
        }
    }

    pub(super) fn sync_display_mode(&mut self, ctx: &Context, root: Option<HWND>, benchmark: bool) {
        if let Some(root) = root
            && self.native_viewport
            && !self.minimized
        {
            let mode = self.preferences.display_mode;
            let caption = self.content.lock().expect("Dashboard content").caption;
            let presentation = self
                .display_native
                .sync(mode, caption, root, benchmark)
                .filter(|state| state.applied());
            if let Some(presentation) = presentation
                && self.reported_display != Some(presentation)
            {
                self.reported_display = Some(presentation);
                emit_benchmark(BenchmarkEvent::DashboardDisplayMode { presentation });
            }
            let should_retry =
                (benchmark && presentation.is_none()) || !self.display_native.attached();
            if should_retry
                && self
                    .display_retry_until
                    .is_some_and(|deadline| Instant::now() < deadline)
            {
                ctx.request_repaint_after(Duration::from_millis(30));
            } else {
                self.display_retry_until = None;
            }
        }
    }

    pub(super) fn sync_background(
        &mut self,
        ctx: &Context,
        root: Option<HWND>,
        inherited: dashboard_backdrop::Background,
        tint_alpha: u8,
        benchmark: bool,
    ) {
        let Some(root) = root.filter(|_| self.native_viewport && !self.minimized) else {
            return;
        };
        let dark = Palette::active(ctx).dark;
        let presentation = self.background_native.sync(
            root,
            self.preferences.background,
            inherited,
            dark,
            tint_alpha,
        );
        if let Some(wait) = self.background_native.policy_wait() {
            ctx.request_repaint_after(wait);
        }
        let mut content = self.content.lock().expect("Dashboard content");
        if content.background != presentation {
            content.background = presentation;
            ctx.request_repaint_of(id());
            if benchmark && let Some(presentation) = presentation {
                emit_benchmark(BenchmarkEvent::DashboardBackground {
                    presentation,
                    alpha: presentation.alpha(),
                });
            }
        }
        if presentation.is_none()
            && self
                .background_retry_until
                .is_some_and(|deadline| Instant::now() < deadline)
        {
            ctx.request_repaint_after(Duration::from_millis(360));
        } else {
            self.background_retry_until = None;
        }
    }

    fn report_state(&mut self, minimized: bool, native: bool) {
        self.benchmark_state = Some((minimized, native));
        emit_benchmark(BenchmarkEvent::SeparateDashboard {
            open: true,
            minimized,
            native,
        });
    }

    pub(super) fn observe(&mut self, ctx: &Context, state: ViewportObservation, benchmark: bool) {
        if !self.shown() {
            return;
        }
        if state.native && !self.native_viewport {
            self.display_retry_until = Some(Instant::now() + Duration::from_secs(1));
            self.background_retry_until = Some(Instant::now() + Duration::from_secs(2));
        }
        self.native_viewport = state.native;
        if state.closed {
            self.close(ctx, benchmark);
            return;
        }
        self.minimized = state.minimized;
        if benchmark && self.benchmark_state != Some((state.minimized, state.native)) {
            self.report_state(state.minimized, state.native);
        }
        if let Some(placement) = state.placement {
            if std::mem::take(&mut self.restore_position)
                && let (Some(saved), Some(scale)) = (self.saved, state.scale)
                && let Some(display) = target_display(Some(saved))
            {
                let dpi = surface::display_scale(&display).unwrap_or(egui::Vec2::splat(scale));
                let size = egui::Vec2::from(placement.outer_size);
                let target_size = egui::vec2(size.x * dpi.x, size.y * dpi.y) / scale;
                let pos = saved.fit_position(display.work, target_size);
                ctx.send_viewport_cmd_to(
                    id(),
                    ViewportCommand::OuterPosition(pos / (ctx.zoom_factor() * scale)),
                );
                return;
            }
            if self.observed != Some(placement) {
                self.observed = Some(placement);
                self.save_after = Some(Instant::now() + SAVE_DELAY);
            }
        }
    }

    pub(super) fn save_if_due(&mut self, ctx: &Context) {
        if let Some(due) = self.save_after {
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(wait);
            } else {
                self.persist();
            }
        }
    }

    fn persist(&mut self) {
        self.save_after = None;
        if let Some(placement) = self.observed
            && Some(placement) != self.saved
            && profile_json::write(&self.file, &placement).is_ok()
        {
            self.saved = Some(placement);
        }
    }

    pub(super) fn clear_detail(&mut self) {
        self.work = None;
        self.work_error = None;
        self.models = None;
        self.recap = None;
        self.fetch_error = None;
        self.activity = ActivityView::default();
        self.invalidate_activity_frame();
    }

    pub(super) fn restart_detail(&mut self, collector: &Collector, primary: Option<DetailView>) {
        self.demand = None;
        self.work_demand = None;
        self.clear_detail();
        self.watch(collector, primary);
    }

    pub(super) fn refresh_detail(&mut self, collector: &Collector) {
        // A story goes on with what it knows until there is more to tell.
        let recap = self.recap.take();
        self.clear_detail();
        self.recap = recap;
        if self.demand.is_some() {
            self.revision = collector.watch_detail(DetailSurface::Dashboard, self.demand);
        }
        if let Some(range) = self.work_demand {
            self.work_revision = collector.watch_detail(
                DetailSurface::DashboardWork,
                Some(DetailView::DashboardWork(range)),
            );
        }
    }

    fn desired_detail(&self) -> Option<DetailView> {
        if self.showing_recap() {
            Some(DetailView::Recap)
        } else if let Some(query) = self.trend_query() {
            match self.device_scope().map(|scope| scope.mode()) {
                Some(DeviceMode::All) => Some(DetailView::ModelTrends {
                    pricing: true,
                    extended: true,
                }),
                Some(DeviceMode::Peer) => None,
                _ => query.detail(true),
            }
        } else if let Some(scope) = self.device_scope() {
            (scope.local_usage() && self.overview_activity_selected()).then_some(
                DetailView::ModelTrends {
                    pricing: true,
                    extended: true,
                },
            )
        } else if self.shows_activity() {
            Some(DetailView::ModelTrends {
                pricing: true,
                extended: true,
            })
        } else {
            self.overview_period()
                .filter(|&period| dashboard::project_range(period).is_none())
                .map(|_| DetailView::ModelTrends {
                    pricing: false,
                    extended: false,
                })
        }
    }

    pub(super) fn shares_detail(&self, primary: Option<DetailView>) -> bool {
        primary.is_some() && self.device_scope().is_none() && primary == self.desired_detail()
    }

    pub(super) fn watch(&mut self, collector: &Collector, primary: Option<DetailView>) {
        let (scoped, here) = {
            let content = self.content.lock().expect("Dashboard content");
            (content.devices.scoped(), content.devices.local_usage())
        };
        let work = self
            .overview_period()
            .filter(|_| here)
            .map(dashboard::work_range);
        if work != self.work_demand {
            self.work_demand = work;
            self.work = None;
            self.work_error = None;
            self.work_revision = collector.watch_detail(
                DetailSurface::DashboardWork,
                work.map(DetailView::DashboardWork),
            );
        }
        // A visible root view can already be watching the exact same report.
        let demand = self
            .desired_detail()
            .filter(|view| scoped || Some(*view) != primary);
        if demand != self.demand {
            self.demand = demand;
            self.invalidate_activity_frame();
            self.models = None;
            self.recap = None;
            self.fetch_error = None;
            if matches!(
                demand,
                Some(DetailView::Activity | DetailView::ModelTrends { extended: true, .. })
            ) {
                self.activity.load();
            }
            self.revision = collector.watch_detail(DetailSurface::Dashboard, demand);
        }
    }

    pub(super) fn accept(&mut self, revision: u64, result: Result<DetailReport, &'static str>) {
        if self.demand.is_some() && self.revision == revision {
            if self.shows_activity() {
                self.invalidate_activity_frame();
            }
            self.models = None;
            self.fetch_error = None;
            match result {
                Ok(DetailReport::Activity(report)) => self.activity.update(report),
                Ok(DetailReport::Recap(report)) => self.recap = Some(Arc::from(report)),
                Ok(DetailReport::ModelTrends { report, activity }) => {
                    self.models = Some(Arc::new(report));
                    if let Some(activity) = activity {
                        self.activity.update(activity);
                    }
                }
                Err(error) => {
                    self.fetch_error = Some(error);
                    if matches!(
                        self.demand,
                        Some(DetailView::Activity | DetailView::ModelTrends { extended: true, .. })
                    ) {
                        self.activity.fail(error);
                    }
                }
                Ok(
                    DetailReport::Sessions(_)
                    | DetailReport::Projects(_)
                    | DetailReport::DashboardWork(_),
                ) => (),
            }
        }
    }

    pub(super) fn accept_work(
        &mut self,
        revision: u64,
        result: Result<DetailReport, &'static str>,
    ) {
        if self.work_demand.is_some() && self.work_revision == revision {
            match result {
                Ok(DetailReport::DashboardWork(report)) => {
                    self.work = Some(Arc::from(report));
                    self.work_error = None;
                }
                Err(error) => {
                    self.work = None;
                    self.work_error = Some(error);
                }
                Ok(_) => (),
            }
        }
    }

    pub(super) fn work(&self) -> (Option<Arc<crate::usage::WorkReport>>, Option<&'static str>) {
        (self.work.clone(), self.work_error)
    }

    pub(super) fn trend_details(
        &self,
    ) -> (
        Option<&Arc<crate::usage::ModelTrends>>,
        Option<&'static str>,
    ) {
        (self.models.as_ref(), self.fetch_error)
    }

    pub(super) fn overview_details(&self) -> OverviewDetails<'_> {
        let project_range = dashboard::project_range(self.period);
        let projects = self.work.as_ref().map(|work| &work.projects);
        let model = self.models.as_ref();
        let error = self.fetch_error;
        OverviewDetails {
            model,
            model_error: project_range.is_none().then_some(error).flatten(),
            projects: projects.filter(|report| project_range == Some(report.range)),
            projects_loading: project_range.is_some()
                && projects.is_none()
                && self.work_error.is_none(),
            projects_error: project_range.is_some().then_some(self.work_error).flatten(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_of_a_plugin_that_ends_gives_way_to_the_overview() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut window = Window::load(
            directory.path(),
            directory.path(),
            std::sync::mpsc::channel().0,
            Arc::new(Mutex::new(Billing::open(directory.path()))),
            Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                "unused",
            )))),
        );
        let page = DashboardPage::ModelIntelligence;
        window.sync_pages(&ctx, vec![page]);
        assert!(window.content.lock().unwrap().pages.is_empty());
        window.open(&ctx);
        window.set_pane(&ctx, Pane::Plugin(page));
        assert_eq!(window.pane, Pane::Overview);

        window.sync_pages(&ctx, vec![page]);
        window.set_pane(&ctx, Pane::Plugin(page));
        assert_eq!(window.pane, Pane::Plugin(page));
        window.sync_pages(&ctx, Vec::new());
        assert_eq!(window.pane, Pane::Overview);
        let content = window.content.lock().unwrap();
        assert!(content.pane == Pane::Overview && content.pages.is_empty());
        assert!(content.frame.is_none());
    }

    #[test]
    fn a_window_that_nobody_sees_forgets_what_a_plugin_may_not_show() {
        use crate::windows::usage_query::{Answer, Reply};
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut window = Window::load(
            directory.path(),
            directory.path(),
            std::sync::mpsc::channel().0,
            Arc::new(Mutex::new(Billing::open(directory.path()))),
            Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                "unused",
            )))),
        );
        let page = DashboardPage::ModelIntelligence;
        for closed in [true, false] {
            window.open(&ctx);
            window.sync_pages(&ctx, vec![page]);
            window.set_pane(&ctx, Pane::Plugin(page));
            window
                .content
                .lock()
                .unwrap()
                .model_intelligence
                .show_mine();
            let (period, scope) = window.models_request().unwrap();
            let usage = Reply {
                period,
                scope,
                answer: Answer::Unavailable,
            };
            let reading = crate::desktop_plugins::model_intelligence::Reading::Unreadable;
            let frame = model_intelligence::Frame {
                reading,
                usage: Some(usage),
            };
            window.publish_model_intelligence(&ctx, frame);
            if closed {
                window.close(&ctx, false);
            } else {
                window.minimized = true;
            }
            let kept = |window: &Window| {
                let content = window.content.lock().unwrap();
                let usage = match &content.frame {
                    Some(Frame::ModelIntelligence(frame)) => Some(frame.usage.is_some()),
                    _ => None,
                };
                (usage, content.model_intelligence.mine())
            };
            window.limit_models(true, true);
            assert_eq!(kept(&window), (Some(true), true));
            window.limit_models(true, false);
            assert_eq!(kept(&window), (Some(false), true));
            window.limit_models(false, false);
            assert_eq!(kept(&window), (None, false));
        }
    }

    #[test]
    fn display_mode_survives_reopen_and_a_failed_save_keeps_the_native_builder() {
        use dashboard_display_mode::Mode;
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let load = || {
            Window::load(
                directory.path(),
                directory.path(),
                std::sync::mpsc::channel().0,
                Arc::new(Mutex::new(Billing::open(directory.path()))),
                Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                    "unused",
                )))),
            )
        };
        let mut window = load();
        window.open(&ctx);
        window.set_display_mode(&ctx, Mode::Desktop);
        assert_eq!(window.builder.as_ref().unwrap().resizable, Some(false));
        let mut reopened = load();
        reopened.open(&ctx);
        assert_eq!(reopened.preferences.display_mode, Mode::Desktop);
        let file = directory.path().join("occupied");
        std::fs::write(&file, "").unwrap();
        reopened.preferences_file = file.join("settings.json");
        reopened.set_display_mode(&ctx, Mode::Floating);
        assert_eq!(reopened.preferences.display_mode, Mode::Desktop);
        assert_eq!(reopened.builder.as_ref().unwrap().resizable, Some(false));
        assert!(reopened.content.lock().unwrap().settings_error);
    }

    #[test]
    fn publishing_repaints_the_dashboard_only_when_the_frame_changes() {
        let directory = tempfile::tempdir().unwrap();
        let mut window = Window::load(
            directory.path(),
            directory.path(),
            std::sync::mpsc::channel().0,
            Arc::new(Mutex::new(Billing::open(directory.path()))),
            Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                "unused",
            )))),
        );
        let currency = super::super::currency::Settings::open(directory.path()).display();
        let scope = window.content.lock().unwrap().devices.clone();
        let repaints = |publish: &dyn Fn(&Context)| {
            let ctx = Context::default();
            publish(&ctx);
            ctx.has_requested_repaint_for(&id())
        };

        for (tokens, changed) in [(1, true), (1, false), (2, true)] {
            let usage = DeviceUsage::from_local(Some(tokens), None, None, None);
            assert_eq!(
                repaints(&|ctx| window.publish_device_usage(
                    ctx,
                    &scope,
                    window.period,
                    (
                        usage,
                        OverviewFrame::for_devices(
                            window.period,
                            usage,
                            currency,
                            Default::default(),
                            None,
                        ),
                    ),
                    false,
                )),
                changed
            );
        }

        window.set_pane(&Context::default(), Pane::Trends);
        let report = |days: &Arc<_>| RetainedTrends {
            days: Arc::clone(days),
            partial: false,
            missing_detail: Arc::from([]),
        };
        let (first, next) = (Arc::default(), Arc::default());
        for (days, changed) in [(&first, true), (&first, false), (&next, true)] {
            assert_eq!(
                repaints(&|ctx| window.publish_scoped_trends(
                    ctx,
                    &scope,
                    dashboard_trends::scoped::Frame {
                        scope: scope.mode(),
                        today: chrono::NaiveDate::MIN,
                        report: Some(report(days)),
                        aliases: Default::default(),
                        currency,
                    },
                )),
                changed
            );
        }
    }

    #[test]
    fn hosted_publication_stays_paired_and_expires() {
        use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
        use serde_json::json;

        fn publication(live: u64, retained: u64, revision: &str) -> Arc<crate::hub::Published> {
            let window = json!({
                "timeZone": "UTC",
                "today": {"key": "2026-12-16", "endsAt": "2026-12-17T00:00:00Z"}
            });
            Arc::new(crate::hub::Published {
                stats: json!({"devices": [
                    {"deviceId": "rust-desktop", "hostname": "Local", "periodWindows": window.clone(), "periods": {"today": {"totalTokens": 999}}},
                    {"deviceId": "peer-1", "hostname": "Peer", "periodWindows": window, "periods": {"today": {"totalTokens": live}}}
                ]}),
                devices: json!({
                    "deviceHistoryRevision": revision,
                    "devices": [
                        {"deviceId": "rust-desktop", "hostname": "Local", "historyAvailable": true, "periodWindows": window.clone(), "history": {"daily": [{"date": "2026-12-15", "tokens": 10}]}, "periods": {"today": {"totalTokens": 999}}},
                        {"deviceId": "peer-1", "hostname": "Peer", "historyAvailable": true, "periodWindows": window, "history": {"daily": [{"date": "2026-12-15", "tokens": retained}]}, "periods": {"today": {"totalTokens": live}}}
                    ]
                }),
                history: json!({}),
            })
        }

        let peer_tokens = |feed: &DeviceFeed, at: DateTime<Utc>| {
            feed.devices
                .iter()
                .find(|device| device.id == "peer-1")
                .unwrap()
                .accounting("today", at)
                .unwrap()
                .tokens
        };
        let retained_tokens = |window: &mut Window, feed: &DeviceFeed, at: DateTime<Utc>| {
            let history = window.dashboard_hosted_history().expect("hosted history");
            let peer = feed
                .devices
                .iter()
                .find(|device| device.id == "peer-1")
                .unwrap();
            history
                .device("peer-1")
                .unwrap()
                .derived(
                    peer,
                    crate::hub::history::dashboard::DerivedRange::Yesterday,
                    at,
                )
                .unwrap()[&NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()]
                .tokens
        };

        let directory = tempfile::tempdir().unwrap();
        let mut window = Window::load(
            directory.path(),
            directory.path(),
            std::sync::mpsc::channel().0,
            Arc::new(Mutex::new(Billing::open(directory.path()))),
            Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                "unused",
            )))),
        );
        let start = Instant::now();
        let observed: DateTime<Utc> = "2026-12-16T12:00:00Z".parse().unwrap();
        let first = publication(20, 50, "rev-1");
        let second = publication(30, 70, "rev-2");

        let feed = window.hosted_feed(start, observed, || Some(first));
        assert_eq!(feed.source, DeviceSource::Hosted);
        assert!(feed.ready);
        assert_eq!(peer_tokens(&feed, observed), 20);
        assert_eq!(retained_tokens(&mut window, &feed, observed), 50);
        assert!(window.hosted_history.is_some());

        let fetched = std::cell::Cell::new(false);
        let just_before = start + Duration::from_millis(999);
        let clock_ahead = observed + ChronoDuration::seconds(2);
        let feed = window.hosted_feed(just_before, clock_ahead, || {
            fetched.set(true);
            Some(second.clone())
        });
        assert!(!fetched.get());
        assert_eq!(peer_tokens(&feed, clock_ahead), 20);
        assert_eq!(retained_tokens(&mut window, &feed, clock_ahead), 50);

        let fetched = std::cell::Cell::new(false);
        let boundary = start + Duration::from_secs(1);
        let clock_behind = observed - ChronoDuration::seconds(2);
        let feed = window.hosted_feed(boundary, clock_behind, || {
            fetched.set(true);
            Some(second.clone())
        });
        assert!(fetched.get());
        assert_eq!(peer_tokens(&feed, clock_behind), 30);
        assert_eq!(retained_tokens(&mut window, &feed, clock_behind), 70);

        let missing_at = boundary + Duration::from_secs(1);
        let feed = window.hosted_feed(missing_at, clock_behind, || None);
        assert_eq!(feed.source, DeviceSource::Hosted);
        assert!(feed.ready);
        assert!(feed.devices.is_empty());
        assert_eq!(feed.local_id.as_deref(), Some("rust-desktop"));
        assert!(
            window.hosted_history.is_none(),
            "missing-publication refresh clears cached history before the getter"
        );
        assert!(window.dashboard_hosted_history().is_none());

        // An agent on this computer sends the usage that the app already shows.
        window.computer = "peer-1".into();
        let at = missing_at + Duration::from_secs(1);
        let feed = window.hosted_feed(at, clock_behind, || Some(second));
        assert!(feed.devices.iter().all(|device| device.id != "peer-1"));
    }

    #[test]
    fn standalone_activity_rebuilds_only_after_the_current_detail_revision_arrives() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut window = Window::load(
            directory.path(),
            directory.path(),
            std::sync::mpsc::channel().0,
            Arc::new(Mutex::new(Billing::open(directory.path()))),
            Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                "unused",
            )))),
        );
        window.open(&ctx);
        window.set_activity_stage(&ctx, Stage::Activity3d);
        window.demand = window.desired_detail();
        window.revision = 2;
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        window.set_activity_frame(activity_stage::Frame::new(
            today,
            Vec::new(),
            None,
            &Default::default(),
            None,
            None,
        ));
        window.accept(1, Err("Stale collection"));
        assert!(!window.activity_frame_needed(today));
        window.accept(2, Err("Read failed"));
        assert!(window.activity_frame_needed(today));
    }

    #[test]
    fn a_first_provider_from_a_newer_version_keeps_the_other_preferences() {
        let saved = r#"{"show_velocity":false,"preferred_limit_provider":"later"}"#;
        let saved: Preferences = serde_json::from_str(saved).unwrap();
        assert!(!saved.show_velocity && saved.preferred_limit_provider.is_none());
    }

    #[test]
    fn velocity_is_saved_independently_of_window_placement() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let load = || {
            Window::load(
                directory.path(),
                directory.path(),
                std::sync::mpsc::channel().0,
                Arc::new(Mutex::new(Billing::open(directory.path()))),
                Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                    "unused",
                )))),
            )
        };
        let mut window = load();
        assert!(!window.show_velocity());
        window.open(&ctx);
        assert!(window.show_velocity());
        window.set_pane(&ctx, Pane::Trends);
        assert!(!window.show_velocity());
        window.set_pane(&ctx, Pane::Overview);
        assert!(window.show_velocity());
        window.set_show_velocity(&ctx, false);
        assert!(!window.show_velocity());
        assert!(window.observed.is_none());
        let mut reopened = load();
        reopened.open(&ctx);
        assert!(!reopened.show_velocity());
        reopened.set_show_velocity(&ctx, true);
        assert!(reopened.show_velocity());
        let old = serde_json::from_str::<Preferences>(r#"{"show_velocity":false}"#).unwrap();
        assert!(!old.show_velocity);
        assert!(!reopened.content.lock().unwrap().settings_error);
    }

    #[test]
    fn ribbon_preference_preserves_the_velocity_setting_and_rolls_back_on_failure() {
        use dashboard_ribbon::RibbonGrouping::{Tokens, Tools};
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let load = || {
            Window::load(
                directory.path(),
                directory.path(),
                std::sync::mpsc::channel().0,
                Arc::new(Mutex::new(Billing::open(directory.path()))),
                Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                    "unused",
                )))),
            )
        };
        let mut window = load();
        assert_eq!(window.preferences.ribbon_grouping, Tools);
        window.set_show_velocity(&ctx, false);
        window.set_ribbon_grouping(&ctx, Tokens);

        let mut reopened = load();
        assert_eq!(reopened.preferences.ribbon_grouping, Tokens);
        assert!(!reopened.preferences.show_velocity);
        let occupied = directory.path().join("occupied");
        std::fs::write(&occupied, []).unwrap();
        reopened.preferences_file = occupied.join("dashboard-settings.json");
        reopened.set_ribbon_grouping(&ctx, Tools);
        let content = reopened.content.lock().unwrap();
        assert!(content.settings_error);
        assert_eq!(content.preferences.ribbon_grouping, Tokens);
        assert!(!content.preferences.show_velocity);
    }

    #[test]
    fn dashboard_follows_home_heatmap_color_until_a_different_metric_is_saved() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let load = || {
            Window::load(
                directory.path(),
                directory.path(),
                std::sync::mpsc::channel().0,
                Arc::new(Mutex::new(Billing::open(directory.path()))),
                Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                    "unused",
                )))),
            )
        };
        let mut window = load();
        window.sync_home_activity_metric(&ctx, Metric::Tokens);
        window.set_activity_metric(&ctx, Metric::Tokens);
        assert_eq!(window.preferences.activity_metric, None);
        window.set_activity_metric(&ctx, Metric::Cost);
        let mut reopened = load();
        reopened.sync_home_activity_metric(&ctx, Metric::Tokens);
        assert_eq!(reopened.preferences.activity_metric, Some(Metric::Cost));
    }

    #[test]
    fn saves_normal_bounds_and_keeps_an_open_window_when_opened_again() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut window = Window::load(
            directory.path(),
            directory.path(),
            std::sync::mpsc::channel().0,
            Arc::new(Mutex::new(Billing::open(directory.path()))),
            Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                "unused",
            )))),
        );
        window.open(&ctx);
        window.period = Period::Week;
        window.open(&ctx);
        assert!(window.shown());
        assert_eq!(window.period, Period::Week);

        let viewport = egui::ViewportInfo {
            native_pixels_per_point: Some(1.5),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(-605.0, 50.0),
                egui::vec2(950.0, 660.0),
            )),
            outer_rect: Some(egui::Rect::from_min_size(
                egui::pos2(-610.0, 20.0),
                egui::vec2(960.0, 700.0),
            )),
            ..Default::default()
        };
        let bounds = Placement::current(&viewport, 1.0).unwrap();
        assert_eq!(bounds.position, [-915.0, 30.0]);
        assert_eq!(bounds.content_size, [950.0, 660.0]);
        assert_eq!(
            bounds.fit_position(
                surface::Rect {
                    x: -1600,
                    y: 0,
                    width: 1600,
                    height: 1080
                },
                egui::Vec2::from(bounds.outer_size),
            ),
            egui::pos2(-1440.0, 30.0),
        );
        for viewport in [
            egui::ViewportInfo {
                minimized: Some(true),
                ..viewport.clone()
            },
            egui::ViewportInfo {
                maximized: Some(true),
                ..viewport.clone()
            },
            egui::ViewportInfo {
                fullscreen: Some(true),
                ..viewport
            },
        ] {
            assert!(Placement::current(&viewport, 1.0).is_none());
        }
        window.observed = Some(bounds);
        window.close(&ctx, false);
        assert!(!window.shown());
        let reopened = Window::load(
            directory.path(),
            directory.path(),
            std::sync::mpsc::channel().0,
            Arc::new(Mutex::new(Billing::open(directory.path()))),
            Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                "unused",
            )))),
        );
        assert!(reopened.saved == Some(bounds));
    }

    #[test]
    fn a_window_opened_again_and_again_does_not_grow_between_whole_scales() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let load = || {
            Window::load(
                directory.path(),
                directory.path(),
                std::sync::mpsc::channel().0,
                Arc::new(Mutex::new(Billing::open(directory.path()))),
                Arc::new(Mutex::new(Leaderboard::open(std::path::Path::new(
                    "unused",
                )))),
            )
        };
        for scale in [1.25_f32, 1.5, 1.75] {
            // The main display can have another scale than the one the window returns to.
            for (first, more) in [(scale, 0.0), (scale, 1.0), (scale, 2.0), (1.0, 1.0)] {
                let start = (egui::vec2(760.0, 540.0) * scale).ceil() + egui::Vec2::splat(more);
                let mut pixels = start;
                for _ in 0..10 {
                    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, pixels / scale);
                    let viewport = egui::ViewportInfo {
                        native_pixels_per_point: Some(scale),
                        inner_rect: Some(rect),
                        outer_rect: Some(rect.expand(4.0)),
                        ..Default::default()
                    };
                    let mut window = load();
                    window.open(&ctx);
                    window.observed = Placement::current(&viewport, 1.0);
                    window.close(&ctx, false);
                    let size = load().initial_builder(&ctx).inner_size.unwrap();
                    // Windows gives a window whole pixels, here and after a move.
                    pixels = ((size * first).round() / first * scale).round();
                }
                let change = (pixels - start).abs().max_elem();
                assert!(
                    change <= if first == scale { 0.0 } else { 1.0 },
                    "{first} {scale} {start} {pixels}"
                );
            }
        }
    }
}
