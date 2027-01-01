use super::activity_stage::{self, Metric, Stage};
use super::appearance::Palette;
use super::dashboard_attribution;
use super::dashboard_details;
use super::dashboard_flow;
use super::dashboard_history_summary::Summary;
use super::dashboard_ribbon::{Ribbon, RibbonGrouping, RibbonSlice};
use super::dashboard_window::{DeviceUsage, LifetimeDays, ScopedRates};
use super::detail_tokens;
use super::device_work::{self, Device};
use super::limits_view::{self, compact};
use super::{
    ChartDay, DashboardTab, Page, Period, ProjectRange, TrayApp, UsageView, currency,
    dashboard_work, data_card, model_chart, model_settings,
};
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{bold, bold_font, capitals, display, icons, rows, scaled};
use crate::hub::history::dashboard::DerivedRange;
use crate::live_rate::RateUnit;
use crate::projects::{Project, ProjectReport};
use crate::session_activity::State;
use crate::usage::{
    ByTool, HomeSession, ModelTrends, OverviewCounts, RecentModelReports, Tokens, Tool,
    dashboard_token_parts, with_subagents,
};
use chrono::{Local, Utc};
use eframe::egui::{self, RichText, Ui};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

pub(super) use lower_band::LayoutEvidence as LowerBandLayout;
use lower_band::Pair;

#[derive(Default)]
pub(super) struct Overview {
    project: Option<String>,
    flow_tool: Option<Tool>,
    device_collapsed: bool,
    reported_metrics: Option<(Period, Option<u128>, OverviewCounts)>,
    reported_velocity: Option<(bool, usize, bool)>,
    reported_ribbon: Option<(Period, RibbonGrouping, Vec<RibbonSlice>)>,
    reported_summary: Option<Summary>,
    reported_attribution: Option<(Period, dashboard_attribution::Frame)>,
    attribution: dashboard_attribution::View,
    work: dashboard_work::View,
    details: dashboard_details::View,
    reported_work: Option<(Period, dashboard_work::Evidence)>,
    reported_lower_band: Option<(Period, LowerBandLayout)>,
    flow: dashboard_flow::View,
    reported_flow: Option<(Period, dashboard_flow::Evidence)>,
    activity: activity_stage::View,
    requested_stage: Option<Stage>,
    requested_metric: Option<Metric>,
    switch_rate_unit: bool,
}

impl Overview {
    pub(super) fn activity_request(&mut self) -> (Option<Stage>, Option<Metric>) {
        (self.requested_stage.take(), self.requested_metric.take())
    }

    /// Whether the velocity was selected to show the other unit.
    pub(super) fn switches_rate_unit(&mut self) -> bool {
        std::mem::take(&mut self.switch_rate_unit)
    }

    pub(super) fn pick_activity(&mut self, day: Option<chrono::NaiveDate>) {
        self.activity.benchmark_pick(day);
    }

    pub(super) fn close_activity(&mut self) {
        self.activity.leave();
    }

    pub(super) fn close_drawer(&mut self) {
        self.details.clear();
    }

    pub(super) fn close_flow(&mut self) {
        self.flow.clear();
    }

    pub(super) fn skyline_command(&mut self, command: activity_stage::skyline::Control) {
        self.activity.benchmark_skyline(command);
    }

    fn stage_header(
        &mut self,
        ui: &mut Ui,
        stage: Stage,
        metric: Metric,
        activity: Option<&activity_stage::Frame>,
    ) {
        let language = desktop_locale::language(ui);
        let stages = [
            (Stage::Flow, Text::DashboardActivityFlow),
            (Stage::Activity3d, Text::DashboardActivity3d),
            (Stage::Activity2d, Text::DashboardActivity2d),
        ]
        .map(|(value, label)| (value, language.text(label)));
        let metrics = [
            (Metric::Tokens, Text::DashboardActivityTokens),
            (Metric::Cost, Text::DashboardActivityCost),
        ]
        .map(|(value, label)| (value, language.text(label)));
        let (mut stage, mut metric) = (stage, metric);
        rows::strip_row(ui, 10.0, |ui| {
            let mut width = rows::segments_width(ui, 10.0, stages.map(|(_, name)| name));
            let shown = stage.is_activity();
            if shown {
                let title = language.text(Text::DashboardActivityTitle);
                ui.label(bold(ui, title).size(scaled(ui, 12.0)));
                width += rows::segments_width(ui, 10.0, metrics.map(|(_, name)| name))
                    + ui.spacing().item_spacing.x;
                let room = ui.available_size_before_wrap().x - width;
                if let Some(peak) = activity.and_then(|activity| activity.peak_label(ui))
                    && rows::text_width(ui, &peak) < room
                {
                    let color = Palette::workspace(ui).secondary;
                    ui.label(RichText::new(peak).size(scaled(ui, 10.5)).color(color));
                }
            }
            rows::push_right(ui, width);
            if shown && rows::segments(ui, 10.0, &mut metric, &metrics) {
                self.requested_metric = Some(metric);
            }
            if rows::segments(ui, 10.0, &mut stage, &stages) {
                self.requested_stage = Some(stage);
            }
        });
        ui.add_space(11.0 - ui.spacing().item_spacing.y);
    }
}

pub(super) fn project_range(period: Period) -> Option<ProjectRange> {
    Some(match period {
        Period::Today => ProjectRange::Today,
        Period::Last7 => ProjectRange::Last7,
        Period::Last30 => ProjectRange::Last30,
        Period::Month => ProjectRange::Month,
        Period::AllTime => ProjectRange::AllTime,
        Period::Yesterday | Period::Week => return None,
    })
}

/// The dates of the sessions and projects in the Dashboard.
pub(super) fn work_range(period: Period) -> ProjectRange {
    match period {
        Period::Yesterday => ProjectRange::Yesterday,
        Period::Week => ProjectRange::Week,
        period => project_range(period).expect("dashboard range"),
    }
}

pub(super) fn tabs(ui: &mut Ui, tab: &mut DashboardTab) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (value, label) in [
            (DashboardTab::Overview, Text::Overview),
            (DashboardTab::Activity, Text::Activity),
        ] {
            ui.selectable_value(
                tab,
                value,
                RichText::new(desktop_locale::text(ui, label)).size(scaled(ui, 11.0)),
            );
        }
    });
}

pub(super) struct OverviewDetails<'a> {
    pub model: Option<&'a Arc<ModelTrends>>,
    pub model_error: Option<&'static str>,
    pub projects: Option<&'a Arc<ProjectReport>>,
    pub projects_loading: bool,
    pub projects_error: Option<&'static str>,
}

pub(super) enum Destination {
    Session(Tool, String, crate::session_history::SessionRange),
    Limits,
    /// Only this device from now on, or this computer.
    Device(Option<String>),
    EveryDevice,
}

impl TrayApp {
    pub(super) fn dashboard_overview(&mut self, ui: &mut Ui) {
        self.sync_detail_visibility(ui.ctx());
        let mut overview = std::mem::take(&mut self.overview);
        let details = self.primary_overview_details();
        let open = self.draw_dashboard_overview(ui, &mut overview, self.period, details);
        if overview.switches_rate_unit() {
            self.home_settings.switch_rate_unit();
            ui.ctx().request_repaint();
        }
        self.overview = overview;
        self.report_live_rate(self.live_rate.reading(Instant::now()));
        self.open_from_overview(ui.ctx(), open);
    }

    pub(super) fn primary_overview_details(&self) -> OverviewDetails<'_> {
        OverviewDetails {
            model: self.model_trends.as_ref(),
            model_error: self.model_trends_error,
            projects: self.project_view.report.as_ref(),
            projects_loading: self.project_view.loading,
            projects_error: self.project_view.error,
        }
    }

    pub(super) fn open_from_overview(&mut self, ctx: &egui::Context, open: Option<Destination>) {
        match open {
            Some(Destination::Session(tool, id, range)) => {
                let already_watching = self.page == Page::Sessions
                    && self.detail_view == Some(crate::usage::DetailView::Sessions);
                let all = crate::session_history::SessionRange::AllDates;
                self.session_view.open_from_home(Some((tool, id)), all);
                self.session_view.range = range;
                self.hub_receiver.local_sessions();
                self.set_page(Page::Sessions, ctx);
                if already_watching {
                    self.refresh_detail();
                }
            }
            Some(Destination::Limits) => self.set_page(Page::Limits, ctx),
            Some(Destination::EveryDevice) => self.dashboard_window.select_device(ctx, 0),
            Some(Destination::Device(id)) => self.dashboard_window.show_device(ctx, id.as_deref()),
            None => (),
        }
    }

    pub(super) fn draw_dashboard_overview(
        &self,
        ui: &mut Ui,
        overview: &mut Overview,
        period: Period,
        details: OverviewDetails<'_>,
    ) -> Option<Destination> {
        self.prepare_dashboard_overview(period, details, false)
            .draw(ui, overview, self.benchmark, None, Default::default())
    }

    pub(super) fn prepare_dashboard_overview(
        &self,
        period: Period,
        details: OverviewDetails<'_>,
        standalone: bool,
    ) -> OverviewFrame {
        let range = project_range(period);
        let (usage, days, range_usage) = self.dashboard_range_usage(period, None);
        let today = usage.today;
        let totals = range_usage.totals.as_ref().map(|total| total.iter().sum());
        let model_report = details.model.filter(|report| {
            details.model_error.is_none()
                && report.through == today
                && days.first().is_none_or(|day| report.first <= day.date)
        });
        let snapshot = usage.snapshot.filter(|_| period == Period::Today);
        let report = details
            .projects
            .filter(|r| r.day == today && Some(r.range) == range);
        let report_matches =
            report.is_some_and(|report| Some(&report.totals) == range_usage.totals.as_ref());
        let freshness = self.usage_freshness();
        let lifetime =
            verified_lifetime_overview(usage, freshness, self.lifetime_overview.as_deref());
        let history_summary = standalone.then(|| {
            lifetime
                .zip(usage.lifetime)
                .map(|(overview, report)| {
                    Summary::new(overview, report, &self.model_settings.aliases)
                })
                .unwrap_or_default()
        });
        let attribution = standalone.then(|| {
            let report = attribution_report(
                usage,
                period,
                &days,
                freshness,
                range_usage.pricing,
                &self.retained_history_days,
            );
            dashboard_attribution::Frame::new(
                range_usage.totals,
                report,
                &self.model_settings.aliases,
            )
        });
        let metrics = overview_metrics(
            usage,
            period,
            &days,
            freshness,
            range_usage.pricing.is_some(),
            lifetime,
        );
        let parts = snapshot.map(|s| token_parts(s.tools.values())).or_else(|| {
            report
                .filter(|_| report_matches)
                .map(|report| token_parts(report.rows.iter().map(|row| &row.tokens)))
        });
        let separate_parts = totals
            .filter(|_| standalone)
            .map(|total| self.dashboard_token_parts(usage, period, &days, total, freshness));
        let cost = dashboard_price(&range_usage).or_else(|| {
            // The ranges between today and this month have their own reports.
            let detail = usage.detail_for_period(period, freshness, &self.retained_history_days);
            dashboard_price(&detail)
        });
        let status = if range.is_none() {
            details
                .model_error
                .or(totals.is_none().then_some("Daily usage is unavailable."))
                .or(model_report.is_none().then_some("Reading model usage…"))
        } else if details.projects_loading && !report_matches {
            Some("Reading workspace usage…")
        } else if let Some(error) = details.projects_error {
            Some(error)
        } else if report.is_some() && !report_matches {
            Some("Workspaces cover the available source logs.")
        } else {
            None
        };
        OverviewFrame {
            period,
            totals,
            by_tool: range_usage.totals,
            metrics,
            metrics_dates_partial: period == Period::AllTime
                && lifetime.is_some_and(|overview| !overview.dates_complete),
            parts,
            separate_parts,
            days,
            model_report: model_report.cloned(),
            projects: report.cloned(),
            status,
            cost,
            currency: self.currency.display(),
            velocity: self.live_rate.velocity(Instant::now(), |model| {
                model_settings::label(&self.model_settings.aliases, model)
            }),
            rate_unit: self.home_settings.rate_unit(),
            home_sessions: Arc::clone(&self.home_sessions),
            limits: self.dashboard_limits(),
            history_summary,
            attribution,
            aliases: if standalone {
                self.model_settings.aliases.clone()
            } else {
                Default::default()
            },
            activity: None,
            work: None,
            work_error: false,
            scoped: None,
        }
    }

    pub(super) fn dashboard_device_accounting(
        &self,
        period: Period,
        derived: Option<DerivedRange>,
    ) -> (DeviceUsage, Option<&crate::usage::ModelReport>) {
        let (usage, days, mut range) = self.dashboard_range_usage(period, derived);
        if let Some(derived) = derived {
            range.pricing = usage.gated_pricing(
                usage
                    .recent
                    .and_then(|recent| recent.range(derived.local())),
                days.iter().cloned(),
                range.totals,
                self.usage_freshness(),
                &self.retained_history_days,
            );
        }
        let totals = range.totals.map(|tokens| tokens.into_iter().sum());
        let parts = totals.map(|total| {
            self.dashboard_token_parts(usage, period, &days, total, self.usage_freshness())
        });
        let fresh = self.usage_freshness();
        let lifetime = verified_lifetime_overview(usage, fresh, self.lifetime_overview.as_deref());
        let mut accounting =
            DeviceUsage::from_local(totals, dashboard_price(&range), parts, range.totals);
        if totals.is_some() {
            accounting.counts = overview_metrics(
                usage,
                period,
                &days,
                fresh,
                range.pricing.is_some(),
                lifetime,
            );
        }
        (accounting, range.pricing)
    }

    fn dashboard_range_usage(
        &self,
        period: Period,
        derived: Option<DerivedRange>,
    ) -> (UsageView<'_>, Vec<ChartDay>, super::RangeUsage<'_>) {
        let usage = UsageView::current(
            Local::now().date_naive(),
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let (days, range) = if let Some(derived) = derived {
            let days: Vec<_> = super::chart_rows_between(
                derived.bounds(usage.today),
                usage.today,
                usage.history,
                usage.snapshot,
            )
            .collect();
            let range = usage.range(period, usage.totals(period, days.iter().cloned()));
            (days, range)
        } else {
            match period {
                Period::Today | Period::AllTime => (Vec::new(), usage.range(period, None)),
                period => usage.selected_range(period),
            }
        };
        (usage, days, range)
    }

    pub(super) fn dashboard_lifetime(&self) -> (DeviceUsage, Option<Arc<LifetimeDays>>) {
        let (usage, _) = self.dashboard_device_accounting(Period::AllTime, None);
        let (local, _, _) = self.dashboard_range_usage(Period::AllTime, None);
        let dates = verified_lifetime_overview(
            local,
            self.usage_freshness(),
            self.lifetime_overview.as_deref(),
        )
        .filter(|overview| overview.dates_complete)
        .map(|overview| Arc::clone(&overview.date_tokens));
        (usage, dates)
    }

    fn dashboard_token_parts(
        &self,
        usage: UsageView<'_>,
        period: Period,
        days: &[ChartDay],
        total: u128,
        freshness: super::export::Freshness,
    ) -> [u128; 5] {
        let known = match period {
            Period::Today => usage
                .snapshot
                .map_or([0; 4], |snapshot| token_parts(snapshot.tools.values())),
            Period::AllTime => usage
                .lifetime
                .filter(|_| freshness.lifetime)
                .map_or([0; 4], |report| {
                    token_parts(report.tools.values().map(|row| &row.tokens))
                }),
            _ => {
                // The kinds of a day are known for all of its tools together.
                let sorted = |day: &&ChartDay| usage.left_out(period, day) == 0;
                let days: Vec<_> = days.iter().filter(sorted).cloned().collect();
                range_token_parts(usage, &days, freshness, &self.retained_history_days)
            }
        };
        token_anatomy(total, known)
    }
}

pub(super) fn dashboard_price(range: &super::RangeUsage<'_>) -> Option<(f64, u128, u128)> {
    range.pricing.map(|pricing| {
        let total = pricing.tool_totals().into_iter().sum();
        let (usd, unpriced) = pricing.pricing_totals();
        (usd, total, unpriced)
    })
}

pub(super) struct OverviewFrame {
    period: Period,
    totals: Option<u128>,
    by_tool: Option<ByTool<u128>>,
    metrics: OverviewCounts,
    metrics_dates_partial: bool,
    parts: Option<[u128; 4]>,
    separate_parts: Option<[u128; 5]>,
    days: Vec<ChartDay>,
    model_report: Option<Arc<ModelTrends>>,
    projects: Option<Arc<ProjectReport>>,
    status: Option<&'static str>,
    cost: Option<(f64, u128, u128)>,
    currency: currency::Display,
    velocity: crate::live_rate::Velocity,
    rate_unit: RateUnit,
    home_sessions: Arc<[HomeSession]>,
    /// Every limit account in the Dashboard's order, and whether the user set that order.
    pub(super) limits: (Vec<limits_view::Account>, bool),
    pub(super) history_summary: Option<Summary>,
    attribution: Option<dashboard_attribution::Frame>,
    /// Model names for the lower panels and the drawer.
    aliases: super::model_settings::Aliases,
    pub(super) activity: Option<Arc<activity_stage::Frame>>,
    pub(super) work: Option<Arc<crate::usage::WorkReport>>,
    pub(super) work_error: bool,
    scoped: Option<ScopedOverview>,
}

#[derive(PartialEq)]
struct ScopedOverview {
    rate_unavailable: bool,
    rate_partial: bool,
    devices: Vec<Device>,
    usage_partial: bool,
    work_partial: bool,
}

pub(super) fn same_report<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr)
}

impl PartialEq for ChartDay {
    fn eq(&self, other: &Self) -> bool {
        self.date == other.date
            && self.tokens == other.tokens
            && self.other_tokens == other.other_tokens
    }
}

/// Matching frames draw the same content. Reports compare by identity because
/// each update publishes a new one.
impl PartialEq for OverviewFrame {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            period,
            totals,
            by_tool,
            metrics,
            metrics_dates_partial,
            parts,
            separate_parts,
            days,
            model_report,
            projects,
            status,
            cost,
            currency,
            velocity,
            rate_unit,
            home_sessions,
            limits,
            history_summary,
            attribution,
            aliases,
            activity,
            work,
            work_error,
            scoped,
        } = other;
        self.period == *period
            && self.totals == *totals
            && self.by_tool == *by_tool
            && self.metrics == *metrics
            && self.metrics_dates_partial == *metrics_dates_partial
            && self.parts == *parts
            && self.separate_parts == *separate_parts
            && self.days == *days
            && same_report(&self.model_report, model_report)
            && same_report(&self.projects, projects)
            && self.status == *status
            && self.cost == *cost
            && self.currency == *currency
            && self.velocity == *velocity
            && self.rate_unit == *rate_unit
            && self.home_sessions == *home_sessions
            && self.limits == *limits
            && self.history_summary == *history_summary
            && self.attribution == *attribution
            && self.aliases == *aliases
            && same_report(&self.activity, activity)
            && same_report(&self.work, work)
            && self.work_error == *work_error
            && self.scoped == *scoped
    }
}

impl OverviewFrame {
    pub(super) fn for_devices(
        period: Period,
        usage: DeviceUsage,
        currency: currency::Display,
        work: device_work::Frame,
        report: Option<&crate::usage::ModelReport>,
    ) -> Self {
        let by_tool = usage.tools;
        let work_partial = work.work.as_ref().is_some_and(|report| report.partial);
        let work_report = work.work.map(|report| Arc::clone(&report.report));
        let covered = usage.tokens.filter(|_| !usage.partial());
        let attribution =
            dashboard_attribution::Frame::scoped(covered, by_tool, report, &work.aliases);
        Self {
            period,
            totals: usage.tokens,
            by_tool,
            metrics: usage.counts,
            metrics_dates_partial: false,
            parts: None,
            separate_parts: usage.parts,
            days: Vec::new(),
            model_report: None,
            projects: None,
            status: None,
            cost: usage.price,
            currency,
            velocity: Default::default(),
            rate_unit: RateUnit::TokensPerSecond,
            home_sessions: work.live,
            limits: (Vec::new(), false),
            history_summary: None,
            attribution: Some(attribution),
            aliases: work.aliases,
            activity: None,
            work: work_report,
            work_error: work.error,
            scoped: Some(ScopedOverview {
                rate_unavailable: false,
                rate_partial: false,
                devices: work.devices,
                usage_partial: usage.partial(),
                work_partial,
            }),
        }
    }

    pub(super) fn set_scoped_rates(&mut self, rates: ScopedRates, unit: RateUnit) {
        self.velocity = rates.velocity;
        self.rate_unit = unit;
        if let Some(scope) = &mut self.scoped {
            scope.rate_unavailable = rates.unavailable;
            scope.rate_partial = rates.partial;
        }
    }

    pub(super) fn draw(
        &self,
        ui: &mut Ui,
        overview: &mut Overview,
        benchmark: bool,
        preferences: Option<super::dashboard_window::Preferences>,
        pointer: super::dashboard_display_mode::PointerFrame,
    ) -> Option<Destination> {
        let show_velocity = preferences.is_none_or(|prefs| prefs.show_velocity);
        let show_limits = preferences.is_none_or(|prefs| prefs.show_limits);
        let Self {
            period,
            totals,
            metrics,
            parts,
            status,
            ..
        } = *self;
        if benchmark && overview.reported_metrics != Some((period, totals, metrics)) {
            overview.reported_metrics = Some((period, totals, metrics));
            super::emit_benchmark(super::BenchmarkEvent::OverviewMetrics {
                period,
                tokens: totals,
                messages: metrics.messages,
                active_ms: metrics.active_ms,
            });
        }
        let cost = hero_cost(desktop_locale::language(ui), self.currency, self.cost);
        let now = Instant::now();
        let active_rate = self.velocity.current.filter(|(_, expires)| *expires > now);
        let flow_is_current = dashboard_flow::shows_current_activity(period);
        let flow_stage = preferences.is_some_and(|prefs| prefs.activity_stage == Stage::Flow);
        let flow_needs_rate = flow_is_current && flow_stage;
        if let Some((_, expires)) = active_rate.filter(|_| show_velocity || flow_needs_rate) {
            ui.ctx()
                .request_repaint_after(expires.saturating_duration_since(now));
        }
        let has_rate = show_velocity && active_rate.is_some();

        let now = Utc::now();
        let work_data = dashboard_work::Data {
            report: self.work.as_ref(),
            error: self.work_error,
            totals: self.by_tool,
            range_total: totals,
            range_cost: self.cost,
            parts: self.separate_parts,
            attribution: self.attribution.as_ref(),
            live: &self.home_sessions,
            current: flow_is_current,
            rate: active_rate
                .filter(|_| flow_is_current)
                .map(|(rate, _)| rate.value(RateUnit::TokensPerSecond)),
            aliases: &self.aliases,
            devices: self.scoped.as_ref().map(|scope| scope.devices.as_slice()),
            display: self.currency,
            now,
        };
        overview.work.rows.update(&work_data, ui.ctx());
        // A session that waits counts, and subagents count with the session that started them. The
        // list below knows more of them than the rows of Home.
        let listed = flow_is_current && self.work.is_some();
        let running = if listed {
            overview.work.rows.active
        } else {
            let running = with_subagents(&self.home_sessions, now);
            let running = running.iter().filter(|row| row.state(now) != State::Idle);
            running.count()
        };
        if let Some(expiry) = self
            .home_sessions
            .iter()
            .filter_map(|row| row.expires_after(now))
            .min()
        {
            ui.ctx().request_repaint_after(expiry);
        }
        let running_in_hero = if show_velocity { 0 } else { running };
        let velocity_state = (show_velocity, running_in_hero, has_rate);
        if benchmark && preferences.is_some() && overview.reported_velocity != Some(velocity_state)
        {
            overview.reported_velocity = Some(velocity_state);
            super::emit_benchmark(super::BenchmarkEvent::DashboardVelocity {
                visible: show_velocity,
                running_in_hero,
                has_rate,
            });
        }
        let grouping = preferences.map(|prefs| prefs.ribbon_grouping);
        let parts = if grouping.is_some() {
            self.separate_parts
        } else {
            parts.map(|[input, read, write, output]| [input, read, write, output, 0])
        };
        let ribbon = Ribbon::new(grouping, parts, self.by_tool.as_ref());
        if benchmark && preferences.is_some() {
            let changed = overview.reported_ribbon.as_ref().is_none_or(
                |(old_period, old_group, old_slices)| {
                    *old_period != period
                        || *old_group != ribbon.grouping
                        || *old_slices != ribbon.slices
                },
            );
            if changed {
                overview.reported_ribbon = Some((period, ribbon.grouping, ribbon.slices.clone()));
                super::emit_benchmark(super::BenchmarkEvent::DashboardRibbon {
                    period,
                    grouping: ribbon.grouping,
                    slices: ribbon.slices.clone(),
                });
            }
        }
        let mut open = None;
        let mut drawer_open = None;
        let mut open_limits = false;
        egui::ScrollArea::vertical()
            .id_salt("dashboard-overview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let hero = |ui: &mut Ui| {
                    // The main window shows the total above every view.
                    let total = preferences.is_some().then_some((totals, cost.as_str()));
                    usage_card(ui, total, &ribbon, metrics, running_in_hero);
                    if self.metrics_dates_partial {
                        ui.small(desktop_locale::phrase(
                            ui,
                            "Time and messages include dated records only",
                        ));
                    }
                    if let Some(scope) = &self.scoped {
                        let notice = if scope.usage_partial {
                            Some(Text::DashboardPartialDevices)
                        } else {
                            totals.is_none().then_some(Text::UsageUnavailable)
                        };
                        if let Some(notice) = notice {
                            ui.small(desktop_locale::text(ui, notice));
                        }
                    }
                };
                let velocity = |ui: &mut Ui, _: f32| {
                    let unavailable = self
                        .scoped
                        .as_ref()
                        .is_some_and(|scope| scope.rate_unavailable);
                    let partial = self.scoped.as_ref().is_some_and(|scope| scope.rate_partial);
                    if velocity::card(
                        ui,
                        &self.velocity,
                        active_rate.is_some(),
                        self.rate_unit,
                        running,
                        unavailable,
                    ) {
                        overview.switch_rate_unit = true;
                    }
                    if partial && !unavailable {
                        ui.small(desktop_locale::text(ui, Text::DashboardPartialDevices));
                    }
                };
                let wide = ui.available_width() > 930.0;
                let (accounts, ordered) = &self.limits;
                let limits = compact::Options {
                    highlight: preferences.is_none_or(|prefs| prefs.highlight_low_limits),
                    ordered: *ordered,
                    dashboard: preferences.is_some(),
                    ..compact::Options::DASHBOARD
                };
                if show_velocity {
                    let pair = Pair {
                        names: ["hero", "velocity"],
                        beside: wide.then_some(0.66),
                        least_height: 0.0,
                    };
                    lower_band::draw(ui, pair, hero, velocity);
                } else {
                    data_card(ui, hero);
                }
                lower_band::gap(ui);
                let stage_view = preferences.map(|prefs| prefs.activity_stage as u8);
                let stage = |ui: &mut Ui| {
                    if let Some(preferences) = preferences {
                        let stage = preferences.activity_stage;
                        let metric = preferences.activity_metric.unwrap_or_default();
                        overview.stage_header(ui, stage, metric, self.activity.as_deref());
                        if stage.is_activity() {
                            if let Some(activity) = &self.activity {
                                overview.activity.draw(
                                    ui,
                                    activity,
                                    (stage, metric),
                                    self.currency,
                                    benchmark,
                                    pointer,
                                );
                            } else {
                                let status = if self.scoped.is_some() {
                                    Text::UsageUnavailable
                                } else {
                                    Text::CollectingUsage
                                };
                                ui.small(desktop_locale::text(ui, status));
                            }
                            return;
                        }
                        if let Some(attribution) = &self.attribution {
                            let data = dashboard_flow::Data {
                                page: &work_data,
                                rows: &overview.work.rows,
                                attribution,
                                settings: preferences.flow,
                            };
                            let (clicked, evidence) = egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(2, 0))
                                .show(ui, |ui| overview.flow.draw(ui, data, benchmark))
                                .inner;
                            drawer_open = clicked.or(drawer_open.take());
                            if overview.flow.wants_list() {
                                overview.work.show_all();
                            }
                            if let Some(evidence) = evidence
                                && overview.reported_flow.as_ref().is_none_or(
                                    |(previous, state)| *previous != period || *state != evidence,
                                )
                            {
                                super::emit_benchmark(super::BenchmarkEvent::DashboardFlow {
                                    period,
                                    evidence: evidence.clone(),
                                });
                                overview.reported_flow = Some((period, evidence));
                            }
                            return;
                        }
                    }
                    if project_range(period).is_none() {
                        overview.tool_topology(
                            ui,
                            &self.days,
                            self.model_report.as_deref(),
                            totals,
                            status,
                        );
                    } else {
                        open = overview.topology(
                            ui,
                            self.projects.as_deref(),
                            totals,
                            &self.home_sessions,
                            status,
                        );
                    }
                };
                let topology = |ui: &mut Ui| {
                    let animated = super::motion::visible(ui);
                    super::motion::height(ui, "stage", stage_view, animated, stage);
                };
                let draw_limits = |ui: &mut Ui, height: f32| {
                    if preferences.is_some() {
                        compact::dashboard(ui, accounts, limits, height);
                    } else {
                        open_limits = compact::home(ui, accounts, limits);
                    }
                };
                let split = show_limits
                    && if flow_stage {
                        ui.ctx().viewport_rect().width() > 960.0
                    } else {
                        wide
                    };
                let ratio = if flow_stage {
                    1.85 / (1.85 + 0.95)
                } else {
                    0.66
                };
                let band = |ui: &mut Ui| {
                    if split || (show_limits && preferences.is_some()) {
                        let pair = Pair {
                            names: ["stage", "limits"],
                            beside: split.then_some(ratio),
                            least_height: 0.0,
                        };
                        lower_band::draw(ui, pair, topology, draw_limits);
                    } else {
                        data_card(ui, topology);
                    }
                };
                if flow_stage {
                    lower_band::centered(ui, band);
                } else {
                    band(ui);
                }
                let summary_bottom = if let Some(summary) = &self.history_summary {
                    lower_band::gap(ui);
                    lower_band::centered(ui, |ui| {
                        let margin = egui::Margin::symmetric(0, 13);
                        let card = super::data_card_frame(ui).inner_margin(margin);
                        card.show(ui, |ui| summary.draw(ui, self.currency));
                    });
                    if benchmark && overview.reported_summary.as_ref() != Some(summary) {
                        super::emit_benchmark(super::BenchmarkEvent::DashboardHistorySummary {
                            summary: summary.clone(),
                        });
                        overview.reported_summary = Some(summary.clone());
                    }
                    Some(ui.cursor().top())
                } else {
                    None
                };
                if preferences.is_some() {
                    lower_band::gap(ui);
                    let work = &mut overview.work;
                    let attribution = &mut overview.attribution;
                    let mut attribution_open = None;
                    lower_band::centered(ui, |ui| {
                        let beside = ui.ctx().viewport_rect().width() > 960.0;
                        let areas = lower_band::draw(
                            ui,
                            Pair {
                                names: ["work", "attribution"],
                                beside: beside.then_some(0.5),
                                least_height: 288.0,
                            },
                            |ui| {
                                drawer_open = work.draw(ui, &work_data).or(drawer_open.take());
                                if self.scoped.as_ref().is_some_and(|scope| scope.work_partial) {
                                    ui.add_space(6.0);
                                    ui.small(desktop_locale::text(
                                        ui,
                                        Text::DashboardPartialDevices,
                                    ));
                                }
                            },
                            |ui, _| {
                                if let Some(frame) = &self.attribution {
                                    let counts =
                                        self.work.as_ref().map(|report| &report.conversations);
                                    attribution_open =
                                        attribution.draw(ui, frame, counts, self.currency);
                                }
                            },
                        );
                        if benchmark && self.work.is_some() {
                            let layout =
                                lower_band::LayoutEvidence::capture(ui, summary_bottom, areas);
                            if overview.reported_lower_band.as_ref() != Some(&(period, layout)) {
                                overview.reported_lower_band = Some((period, layout));
                                super::emit_benchmark(super::BenchmarkEvent::DashboardLowerBand {
                                    period,
                                    layout,
                                });
                            }
                        }
                    });
                    drawer_open = attribution_open.or(drawer_open.take());
                    if benchmark && let Some(report) = &self.work {
                        let evidence =
                            dashboard_work::Evidence::from_report(report, &self.home_sessions, now);
                        if overview
                            .reported_work
                            .as_ref()
                            .is_none_or(|(previous, work)| *previous != period || *work != evidence)
                        {
                            super::emit_benchmark(super::BenchmarkEvent::DashboardWork {
                                period,
                                work: evidence.clone(),
                            });
                            overview.reported_work = Some((period, evidence));
                        }
                    }
                }
                if benchmark
                    && let Some(attribution) = &self.attribution
                    && overview
                        .reported_attribution
                        .as_ref()
                        .is_none_or(|(previous, frame)| *previous != period || frame != attribution)
                {
                    super::emit_benchmark(super::BenchmarkEvent::DashboardAttribution {
                        period,
                        attribution: attribution.clone(),
                    });
                    overview.reported_attribution = Some((period, attribution.clone()));
                }
            });
        let mut device = None;
        if preferences.is_some() {
            match drawer_open {
                Some((dashboard_details::Item::OnlyDevice(id), _)) => {
                    device = Some(Destination::Device(id));
                }
                Some((dashboard_details::Item::EveryDevice, _)) => {
                    device = Some(Destination::EveryDevice);
                }
                Some((item, opener)) => overview.details.open(item, opener),
                None => {}
            }
            let rows = &overview.work.rows;
            overview.details.draw(ui, &work_data, rows);
        }
        open.map(|(tool, id)| {
            Destination::Session(tool, id, crate::session_history::SessionRange::AllDates)
        })
        .or(open_limits.then_some(Destination::Limits))
        .or(device)
    }
}

fn token_parts<'a>(tokens: impl IntoIterator<Item = &'a Tokens>) -> [u128; 4] {
    let mut parts = [0; 4];
    for row in tokens {
        for (sum, part) in parts.iter_mut().zip(dashboard_token_parts(row)) {
            *sum += part;
        }
    }
    parts
}

fn range_token_parts(
    usage: UsageView<'_>,
    days: &[ChartDay],
    freshness: super::export::Freshness,
    retained: &[chrono::NaiveDate],
) -> [u128; 4] {
    let mut parts = [0; 4];
    for day in days {
        let known = if day.date == usage.today {
            usage
                .snapshot
                .filter(|snapshot| day.tokens == Some(crate::usage::snapshot_totals(snapshot)))
                .map(|snapshot| token_parts(snapshot.tools.values()))
        } else {
            let live = if freshness.history && freshness.recent && !retained.contains(&day.date) {
                usage
                    .recent
                    .and_then(|reports| reports.overview.get(&day.date))
                    .filter(|row| day.tokens == Some(row.tokens))
                    .map(|row| row.parts)
            } else {
                None
            };
            live.or_else(|| {
                usage
                    .history?
                    .daily(day.date)
                    .filter(|row| day.tokens == Some(row.tokens))
                    .map(|row| row.parts.map(u128::from))
            })
        };
        if let Some(known) = known {
            for (sum, part) in parts.iter_mut().zip(known) {
                *sum += part;
            }
        }
    }
    parts
}

pub(super) fn token_anatomy(total: u128, [input, read, write, output]: [u128; 4]) -> [u128; 5] {
    total
        .checked_sub(input + read + write + output)
        .map_or([0, 0, 0, 0, total], |unclassified| {
            [input, read, write, output, unclassified]
        })
}

pub(super) fn verified_lifetime_overview<'a>(
    usage: UsageView<'_>,
    fresh: super::export::Freshness,
    lifetime: Option<&'a crate::usage::LifetimeOverview>,
) -> Option<&'a crate::usage::LifetimeOverview> {
    lifetime.filter(|report| {
        fresh.snapshot
            && fresh.lifetime
            && usage.lifetime.is_some()
            && usage
                .snapshot
                .is_some_and(|snapshot| report.today == super::snapshot_totals(snapshot))
    })
}

fn attribution_report<'a>(
    usage: UsageView<'a>,
    period: Period,
    days: &[ChartDay],
    fresh: super::export::Freshness,
    pricing: Option<&'a crate::usage::ModelReport>,
    retained: &[chrono::NaiveDate],
) -> Option<&'a crate::usage::ModelReport> {
    match period {
        Period::Today => pricing.filter(|_| fresh.snapshot && fresh.recent),
        Period::AllTime => pricing.filter(|_| fresh.snapshot && fresh.lifetime),
        Period::Month => pricing.filter(|_| {
            fresh.snapshot
                && fresh.history
                && fresh.recent
                && usage.recent.is_some_and(|recent| {
                    days.iter().all(|day| {
                        !retained.contains(&day.date)
                            && match (recent.overview.get(&day.date), day.tokens) {
                                (Some(row), Some(tokens)) => row.tokens == tokens,
                                (None, Some(tokens)) => tokens.iter().all(|&count| count == 0),
                                (_, None) => false,
                            }
                    })
                })
        }),
        _ => usage.detail_for_period(period, fresh, retained).pricing,
    }
}

pub(super) fn overview_metrics(
    usage: UsageView<'_>,
    period: Period,
    days: &[ChartDay],
    fresh: super::export::Freshness,
    month_priced: bool,
    lifetime: Option<&crate::usage::LifetimeOverview>,
) -> OverviewCounts {
    if period == Period::AllTime {
        return lifetime.map_or_else(OverviewCounts::default, |report| report.counts);
    }
    let Some(recent) = usage.recent.filter(|_| fresh.snapshot && fresh.recent) else {
        return OverviewCounts::default();
    };
    match period {
        Period::Today => overview_counts(
            recent,
            [(usage.today, usage.snapshot.map(super::snapshot_totals))],
        ),
        period if fresh.history && (period != Period::Month || month_priced) => {
            overview_counts(recent, days.iter().map(|day| (day.date, day.tokens)))
        }
        _ => OverviewCounts::default(),
    }
}

fn overview_counts(
    recent: &RecentModelReports,
    days: impl IntoIterator<Item = (chrono::NaiveDate, Option<ByTool<u64>>)>,
) -> OverviewCounts {
    let mut result = OverviewCounts::ZERO;
    let mut covered = false;
    for (date, tokens) in days {
        let row = match (recent.overview.get(&date), tokens) {
            (Some(row), Some(tokens)) if row.tokens == tokens => row,
            (None, Some(tokens)) if tokens.iter().all(|&count| count == 0) => continue,
            _ => return OverviewCounts::default(),
        };
        covered = true;
        result = result.add(row.counts);
    }
    if covered {
        result
    } else {
        OverviewCounts::default()
    }
}

pub(super) fn duration_label(milliseconds: u64) -> String {
    let minutes = milliseconds / 60_000 + u64::from(milliseconds % 60_000 >= 30_000);
    if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    }
}

fn hero_cost(
    language: Language,
    currency: currency::Display,
    price: Option<(f64, u128, u128)>,
) -> String {
    price
        .filter(|&(usd, _, unpriced)| unpriced == 0 || usd > 0.0)
        .map_or_else(
            || "—".into(),
            |(usd, _, _)| currency.dashboard_cost(language, usd),
        )
}

/// The contents of the first card.
fn usage_card(
    ui: &mut Ui,
    total: Option<(Option<u128>, &str)>,
    ribbon: &Ribbon,
    metrics: OverviewCounts,
    running: usize,
) {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    if total.is_some() || running > 0 {
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            if total.is_some() {
                let title = capitals(ui, language.text(Text::TotalTokens), 11.0, 0.07);
                ui.label(title.color(palette.secondary));
            }
            if running > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    running_label(ui, language, running);
                });
            }
        });
        ui.add_space(9.0);
    }
    let figures = |ui: &mut Ui| {
        let Some((total, cost)) = total else { return };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let size = (ui.ctx().viewport_rect().width() * 0.036).clamp(30.0, 46.0);
            let amount = total.map_or_else(|| "—".into(), |value| language.count(value));
            let amount = ui.label(
                display(ui, amount)
                    .size(size)
                    .line_height(Some(size * 1.05)),
            );
            if let Some(count) = total.filter(|value| *value >= 1000) {
                let units = detail_tokens::Mode::read(ui);
                let text = format!("≈ {}", units.compact_count(count, language));
                let text = bold(ui, text)
                    .size(scaled(ui, 13.0))
                    .color(palette.secondary);
                let galley = egui::WidgetText::from(text).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Body,
                );
                let (place, response) = ui.allocate_exact_size(
                    egui::vec2(galley.size().x, amount.rect.height()),
                    egui::Sense::hover(),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Label, true, galley.text())
                });
                // Both texts stand on the same line.
                let bottom = place.bottom() - size * 0.05;
                let at = egui::pos2(place.left(), bottom - galley.size().y);
                ui.painter().galley(at, galley, palette.secondary);
            }
        });
        ui.add_space(5.0);
        ui.label(
            RichText::new(cost)
                .size(scaled(ui, 12.0))
                .color(palette.readable()),
        );
    };
    let details = |ui: &mut Ui| {
        let active = metrics.active_ms.map_or_else(|| "—".into(), duration_label);
        let messages = metrics
            .messages
            .map_or_else(|| "—".into(), |count| language.count(count));
        ui.spacing_mut().item_spacing.x = 16.0;
        metric(ui, icons::CLOCK, Text::DashboardHistoryTime, &active);
        metric(
            ui,
            icons::MESSAGE,
            Text::DashboardHistoryMessages,
            &messages,
        );
    };
    if total.is_none() || ui.available_width() < 480.0 {
        figures(ui);
        ui.add_space(6.0);
        ui.horizontal_wrapped(details);
    } else {
        let bounds = ui.available_rect_before_wrap();
        let left = ui.vertical(figures).response.rect;
        let area = egui::Rect::from_x_y_ranges(bounds.x_range(), left.y_range());
        let layout = egui::Layout::right_to_left(egui::Align::Max);
        details(&mut ui.new_child(egui::UiBuilder::new().max_rect(area).layout(layout)));
    }
    if !ribbon.is_empty() {
        ui.add_space(14.0);
        ribbon.draw(ui, palette);
    }
}

/// How many sessions run now, with a dot.
fn running_label(ui: &mut Ui, language: Language, running: usize) {
    let color = Palette::workspace(ui).text.gamma_multiply(0.88);
    let text = dashboard_work::active_text(language, running);
    status_label(ui, &text, color, Palette::workspace(ui).success());
}

/// From right to left.
fn status_label(ui: &mut Ui, text: &str, color: egui::Color32, dot: egui::Color32) {
    ui.spacing_mut().item_spacing.x = 5.0;
    ui.label(RichText::new(text).size(scaled(ui, 10.5)).color(color));
    let (place, _) = ui.allocate_exact_size(egui::Vec2::splat(6.0), egui::Sense::hover());
    // A soft light, and none around a dot that says nothing runs.
    if dot.is_opaque() {
        for (radius, strength) in [(4.5, 0.2), (6.0, 0.1), (7.5, 0.06)] {
            let light = dot.gamma_multiply(strength);
            ui.painter().circle_filled(place.center(), radius, light);
        }
    }
    ui.painter().circle_filled(place.center(), 3.0, dot);
}

/// A value over its label with an icon.
fn metric(ui: &mut Ui, icon: icons::Icon, label: Text, value: &str) {
    let color = Palette::workspace(ui).secondary;
    let label = RichText::new(desktop_locale::text(ui, label)).size(scaled(ui, 11.0));
    let label = egui::WidgetText::from(label.color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let size = egui::vec2(label.size().x + 15.0, 36.0);
    let (place, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    response.widget_info(|| {
        let name = format!("{} {value}", label.text());
        egui::WidgetInfo::labeled(egui::Role::Label, true, name)
    });
    let row = egui::Rect::from_min_max(
        egui::pos2(place.left(), place.bottom() - label.size().y),
        place.max,
    );
    ui.painter().text(
        egui::pos2(place.center().x, row.top() - 3.0),
        egui::Align2::CENTER_BOTTOM,
        value,
        bold_font(ui, 15.0),
        Palette::workspace(ui).text,
    );
    let mark = egui::Rect::from_center_size(
        row.left_center() + egui::vec2(5.5, 0.0),
        egui::Vec2::splat(11.0),
    );
    icons::paint(ui.painter(), icon, mark, color);
    let corner = row.left_top() + egui::vec2(15.0, 0.0);
    ui.painter().galley(corner, label, color);
}

type ModelWeights<'a> = BTreeMap<&'a str, u128>;

#[derive(Default)]
struct ToolFlow<'a> {
    tools: BTreeMap<Tool, ModelWeights<'a>>,
}

impl<'a> ToolFlow<'a> {
    fn new(days: &[ChartDay], report: Option<&'a ModelTrends>) -> Self {
        let mut flow = Self::default();
        for day in days {
            let Some(totals) = day.tokens else { continue };
            let models = report.and_then(|report| report.days.get(&day.date));
            for (tool, count) in Tool::ALL
                .into_iter()
                .zip(totals)
                .filter(|(_, count)| *count != 0)
            {
                let weights = flow.tools.entry(tool).or_default();
                let (rows, remainder) = model_chart::reconcile_tool_models(
                    models.and_then(|models| models.get(&tool)),
                    count.into(),
                );
                for (name, &tokens) in rows
                    .into_iter()
                    .flatten()
                    .filter(|(_, tokens)| **tokens != 0)
                {
                    *weights.entry(name).or_default() += u128::from(tokens);
                }
                if remainder > 0 {
                    *weights.entry(model_chart::UNAVAILABLE).or_default() += remainder;
                }
            }
        }
        flow
    }

    fn models(&self, selected: Option<Tool>) -> ModelWeights<'a> {
        let mut models = ModelWeights::new();
        for (&tool, weights) in &self.tools {
            if selected.is_none_or(|selected| selected == tool) {
                for (&name, &tokens) in weights {
                    *models.entry(name).or_default() += tokens;
                }
            }
        }
        models
    }
}

impl Overview {
    fn tool_topology(
        &mut self,
        ui: &mut Ui,
        days: &[ChartDay],
        report: Option<&ModelTrends>,
        total: Option<u128>,
        status: Option<&str>,
    ) {
        if let Some(status) = status {
            ui.small(RichText::new(status).color(Palette::workspace(ui).secondary));
        }
        let show_flow = |overview: &mut Self, tools: &mut Ui, models: Option<&mut Ui>| {
            let flow = if total.is_some() {
                ToolFlow::new(days, report)
            } else {
                ToolFlow::default()
            };
            if overview
                .flow_tool
                .is_some_and(|tool| !flow.tools.contains_key(&tool))
                && total.is_some()
            {
                overview.flow_tool = None;
            }
            overview.tools(tools, &flow);
            overview.models(models.unwrap_or(tools), &flow);
        };
        if ui.available_width() >= 620.0 {
            ui.add_space(116.0);
            ui.columns(3, |columns| {
                self.device(&mut columns[0], total);
                if !self.device_collapsed {
                    let [_, tools, models] = columns else {
                        unreachable!("three columns")
                    };
                    show_flow(self, tools, Some(models));
                }
            });
        } else {
            self.device(ui, total);
            if !self.device_collapsed {
                show_flow(self, ui, None);
            }
        }
        ui.add_space(6.0);
    }

    fn tools(&mut self, ui: &mut Ui, flow: &ToolFlow<'_>) {
        stage_label(ui, "TOOLS", flow.tools.len());
        let mut tools: Vec<_> = flow
            .tools
            .iter()
            .map(|(&tool, counts)| (Reverse(counts.values().sum::<u128>()), tool))
            .collect();
        tools.sort_unstable();
        let compact = detail_tokens::compact(ui.ctx());
        egui::ScrollArea::vertical()
            .id_salt("overview-flow-tools")
            .max_height(185.0)
            .show_rows(ui, scaled(ui, 41.0), tools.len(), |ui, rows| {
                for (Reverse(tokens), tool) in tools[rows].iter().copied() {
                    let selected = self.flow_tool == Some(tool);
                    if flow_row(
                        ui,
                        tool.name(),
                        Some(&compact.count(tokens)),
                        selected,
                        true,
                    ) {
                        self.flow_tool = (!selected).then_some(tool);
                    }
                }
            });
    }

    fn models(&self, ui: &mut Ui, flow: &ToolFlow<'_>) {
        let mut models: Vec<_> = flow
            .models(self.flow_tool)
            .into_iter()
            .map(|(model, tokens)| (Reverse(tokens), model))
            .collect();
        models.sort_unstable();
        stage_label(ui, "MODELS", models.len());
        let compact = detail_tokens::compact(ui.ctx());
        egui::ScrollArea::vertical()
            .id_salt("overview-flow-models")
            .max_height(185.0)
            .show_rows(ui, scaled(ui, 41.0), models.len(), |ui, rows| {
                for (Reverse(tokens), model) in models[rows].iter().copied() {
                    flow_row(ui, model, Some(&compact.count(tokens)), false, false);
                }
            });
    }

    fn topology(
        &mut self,
        ui: &mut Ui,
        report: Option<&ProjectReport>,
        total: Option<u128>,
        names: &[HomeSession],
        status: Option<&str>,
    ) -> Option<(Tool, String)> {
        let palette = Palette::workspace(ui);
        if let Some(status) = status {
            ui.small(RichText::new(status).color(palette.readable()));
        }
        let projects = report.map_or(&[][..], |report| report.rows.as_slice());
        let mut open = None;
        if ui.available_width() >= 620.0 {
            ui.add_space(116.0);
            ui.columns(3, |columns| {
                self.device(&mut columns[0], total);
                if !self.device_collapsed {
                    self.projects(&mut columns[1], projects);
                    open = selected_project(projects, self.project.as_deref())
                        .and_then(|project| show_sessions(&mut columns[2], project, names));
                }
            });
        } else {
            self.device(ui, total);
            if !self.device_collapsed {
                self.projects(ui, projects);
                if let Some(project) = selected_project(projects, self.project.as_deref()) {
                    open = show_sessions(ui, project, names);
                }
            }
        }
        ui.add_space(6.0);
        open
    }

    fn device(&mut self, ui: &mut Ui, total: Option<u128>) {
        stage_label(ui, "DEVICES", 1);
        let compact = detail_tokens::compact(ui.ctx());
        if flow_row(
            ui,
            super::devices::computer_name(),
            total.map(|total| compact.count(total)).as_deref(),
            !self.device_collapsed,
            true,
        ) {
            self.device_collapsed = !self.device_collapsed;
        }
    }

    fn projects(&mut self, ui: &mut Ui, projects: &[Project]) {
        stage_label(ui, "WORKSPACES", projects.len());
        let selected = selected_project(projects, self.project.as_deref());
        let selected_key = selected.map(project_key);
        let id = ui.scope_id().with("overview-project-scroll");
        let compact = detail_tokens::compact(ui.ctx());
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(185.0)
            .show_rows(ui, scaled(ui, 41.0), projects.len(), |ui, rows| {
                for project in &projects[rows] {
                    let key = project_key(project);
                    if flow_row(
                        ui,
                        &project.name,
                        Some(&compact.count(project.tokens.total())),
                        selected_key == Some(key),
                        true,
                    ) {
                        self.project = Some(key.to_owned());
                    }
                }
            });
    }
}

fn project_key(project: &Project) -> &str {
    project.key.as_deref().unwrap_or("")
}

fn selected_project<'a>(projects: &'a [Project], key: Option<&str>) -> Option<&'a Project> {
    key.and_then(|key| projects.iter().find(|row| project_key(row) == key))
        .or_else(|| projects.first())
}

fn show_sessions(ui: &mut Ui, project: &Project, names: &[HomeSession]) -> Option<(Tool, String)> {
    stage_label(ui, "SESSIONS", project.session_count());
    egui::ScrollArea::vertical()
        .id_salt("overview-project-sessions")
        .max_height(185.0)
        .show_rows(ui, scaled(ui, 41.0), project.session_count(), |ui, rows| {
            for (tool, id) in project.session_keys().skip(rows.start).take(rows.len()) {
                let name = names
                    .iter()
                    .find(|row| row.key.0 == tool && row.key.1 == id)
                    .and_then(|row| row.title.as_deref())
                    .unwrap_or(id);
                let label = format!("{} · {name}", tool.name());
                if flow_row(ui, &label, None, false, true) {
                    return Some((tool, id.to_owned()));
                }
            }
            None
        })
        .inner
}

fn stage_label(ui: &mut Ui, label: &str, count: usize) {
    let palette = Palette::workspace(ui);
    ui.horizontal(|ui| {
        ui.small(RichText::new(label).color(palette.readable()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.small(RichText::new(count.to_string()).color(palette.readable()));
        });
    });
}

fn flow_row(
    ui: &mut Ui,
    label: &str,
    value: Option<&str>,
    selected: bool,
    interactive: bool,
) -> bool {
    let palette = Palette::workspace(ui);
    let sense = if interactive {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let open = ui
        .add(
            egui::Button::new(RichText::new(label).strong())
                .right_text(value.unwrap_or_default())
                .min_size(egui::vec2(ui.available_width(), 41.0))
                .truncate()
                .selected(selected)
                .sense(sense),
        )
        .on_hover_text(label);
    if selected {
        let rect = open.rect.shrink2(egui::vec2(5.0, 4.0));
        ui.painter()
            .hline(rect.x_range(), rect.bottom(), (1.0, palette.accent));
    }
    open.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_history::SessionRange;

    #[test]
    fn scoped_dashboard_ranges_select_their_own_pricing_reports() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let report = |offset| crate::usage::ModelReport {
            unsorted: Default::default(),
            day: today + chrono::Days::new(offset),
            tools: Default::default(),
            models: Default::default(),
            timing: None,
        };
        let recent = RecentModelReports {
            today: report(0),
            month: report(0),
            overview: Default::default(),
            ranges: vec![
                (SessionRange::Yesterday, report(1)),
                (SessionRange::ThisWeek, report(2)),
                (SessionRange::Last7Days, report(3)),
                (SessionRange::Last30Days, report(4)),
            ],
            graph_matched: true,
        };

        for (range, offset) in [
            (DerivedRange::Yesterday, 1),
            (DerivedRange::Week, 2),
            (DerivedRange::Last7, 3),
            (DerivedRange::Last30, 4),
        ] {
            let selected = recent.range(range.local()).unwrap();
            assert_eq!(selected.day, report(offset).day);
        }
    }

    #[test]
    fn this_week_covers_the_same_days_on_every_device() {
        use chrono::{Datelike, Weekday};

        for first in [Weekday::Mon, Weekday::Sat, Weekday::Sun] {
            crate::calendar::set_week_start(first);
            for day in chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
                .unwrap()
                .iter_days()
                .take(14)
            {
                let local = Period::Week.dates(day).unwrap();
                assert_eq!(DerivedRange::Week.bounds(day), Some(local));
                assert_eq!(crate::projects::ProjectRange::Week.bounds(day), Some(local));
                assert_eq!((local.0.weekday(), local.1), (first, day));
                assert!((day - local.0).num_days() < 7);
            }
        }
        crate::calendar::set_week_start(Weekday::Mon);
    }

    #[test]
    fn range_ribbon_uses_retained_categories_only_with_matching_saved_totals() {
        use crate::usage::{ModelReport, OverviewDay, Snapshot, core_counts};
        use chrono::NaiveDate;

        let today = NaiveDate::from_ymd_opt(2027, 1, 10).unwrap();
        let earlier = today.pred_opt().unwrap();
        let retained = earlier.pred_opt().unwrap();
        let snapshot = Snapshot {
            day: today,
            total: 120,
            tools: BTreeMap::from([(
                Tool::Codex,
                Tokens {
                    input: 30,
                    output: 20,
                    cache_read: 60,
                    cache_write: 10,
                    ..Tokens::default()
                },
            )]),
            sessions: Vec::new(),
        };
        let blank_report = || ModelReport {
            unsorted: Default::default(),
            day: today,
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
            timing: None,
        };
        let overview = BTreeMap::from([
            (
                retained,
                OverviewDay {
                    parts: [20, 10, 0, 5],
                    tokens: core_counts(35, 0),
                    counts: OverviewCounts::ZERO,
                },
            ),
            (
                earlier,
                OverviewDay {
                    parts: [10, 20, 5, 15],
                    tokens: core_counts(50, 0),
                    counts: OverviewCounts::ZERO,
                },
            ),
        ]);
        let recent = RecentModelReports {
            graph_matched: true,
            today: blank_report(),
            month: blank_report(),
            overview,
            ranges: Vec::new(),
        };
        let usage = UsageView {
            others: None,
            today,
            snapshot: Some(&snapshot),
            history: None,
            recent: Some(&recent),
            lifetime: None,
        };
        let mut days = [
            ChartDay {
                other_tokens: 0,
                date: retained,
                tokens: Some(core_counts(35, 0)),
            },
            ChartDay {
                other_tokens: 0,
                date: earlier,
                tokens: Some(core_counts(50, 0)),
            },
            ChartDay {
                other_tokens: 0,
                date: today,
                tokens: Some(core_counts(120, 0)),
            },
        ];
        let fresh = super::super::export::Freshness {
            snapshot: true,
            history: true,
            recent: true,
            lifetime: false,
        };
        let parts = range_token_parts(usage, &days, fresh, &[retained]);
        assert_eq!(token_anatomy(205, parts), [40, 80, 15, 35, 35]);
        days[1].tokens = Some(core_counts(49, 0));
        let parts = range_token_parts(usage, &days, fresh, &[retained]);
        assert_eq!(token_anatomy(204, parts), [30, 60, 10, 20, 84]);
        let history = crate::history::History {
            untracked: Default::default(),
            through: today,
            days: Arc::from([crate::history::DailyTotal {
                day: retained,
                tokens: core_counts(35, 0),
                parts: [7, 23, 0, 5],
            }]),
        };
        let retained_usage = UsageView {
            history: Some(&history),
            ..usage
        };
        let cached = super::super::export::Freshness {
            history: false,
            recent: false,
            ..fresh
        };
        let parts = range_token_parts(retained_usage, &days, cached, &[retained]);
        assert_eq!(token_anatomy(204, parts), [37, 83, 10, 25, 49]);
        days[0].tokens = Some(core_counts(36, 0));
        let parts = range_token_parts(retained_usage, &days, cached, &[retained]);
        assert_eq!(token_anatomy(205, parts), [30, 60, 10, 20, 85]);
        assert_eq!(token_anatomy(10, [30, 60, 10, 20]), [0, 0, 0, 0, 10]);
    }

    #[test]
    fn overview_counts_sum_only_graph_rows_that_match_the_selected_usage() {
        use crate::usage::{ModelReport, OverviewDay, core_counts};
        let day = chrono::NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let next = day.succ_opt().unwrap();
        let model_report = || ModelReport {
            unsorted: Default::default(),
            day: next,
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
            timing: None,
        };
        let mut recent = RecentModelReports {
            graph_matched: true,
            ranges: Vec::new(),
            today: model_report(),
            month: model_report(),
            overview: BTreeMap::from([
                (
                    day,
                    OverviewDay {
                        parts: [0; 4],
                        tokens: core_counts(0, 210),
                        counts: OverviewCounts {
                            messages: Some(1),
                            active_ms: Some(0),
                        },
                    },
                ),
                (
                    next,
                    OverviewDay {
                        parts: [0; 4],
                        tokens: core_counts(280, 210),
                        counts: OverviewCounts {
                            messages: Some(3),
                            active_ms: Some(480_004),
                        },
                    },
                ),
            ]),
        };
        let day_counts = overview_counts(&recent, [(next, Some(core_counts(280, 210)))]);
        assert_eq!(
            day_counts,
            OverviewCounts {
                messages: Some(3),
                active_ms: Some(480_004)
            }
        );
        let month = overview_counts(
            &recent,
            [
                (day, Some(core_counts(0, 210))),
                (next, Some(core_counts(280, 210))),
            ],
        );
        assert_eq!(
            month,
            OverviewCounts {
                messages: Some(4),
                active_ms: Some(480_004)
            }
        );
        assert_eq!(
            overview_counts(&recent, [(day, None)]),
            OverviewCounts::default()
        );
        assert_eq!(
            overview_counts(&recent, [(next, Some(core_counts(140, 70)))]),
            OverviewCounts::default()
        );
        let retained = next.succ_opt().unwrap();
        assert_eq!(
            overview_counts(
                &recent,
                [
                    (day, Some(core_counts(0, 210))),
                    (retained, Some(core_counts(10, 0)))
                ]
            ),
            OverviewCounts::default()
        );
        recent.overview.get_mut(&day).unwrap().counts.active_ms = None;
        assert_eq!(
            overview_counts(
                &recent,
                [
                    (day, Some(core_counts(0, 210))),
                    (next, Some(core_counts(280, 210)))
                ]
            ),
            OverviewCounts {
                messages: Some(4),
                active_ms: None
            }
        );
        assert_eq!(duration_label(480_004), "8m");
        assert_eq!(duration_label(3_570_000), "1h 0m");
        assert_eq!(duration_label(0), "0m");
    }

    #[test]
    fn overview_activity_follows_the_displayed_dates_across_months() {
        use crate::history::{DailyTotal, History, window_start};
        use crate::usage::{ModelReport, ModelUsage, OverviewDay, Snapshot, core_counts};
        use chrono::{Days, NaiveDate};

        let today = NaiveDate::from_ymd_opt(2027, 1, 3).unwrap(); // Sunday
        let offsets = [1, 4, 12, 24, 29, 30];
        let previous = |offset| today - Days::new(offset);
        let history = History {
            untracked: Default::default(),
            through: today,
            days: window_start(today)
                .iter_days()
                .take_while(|&date| date < today)
                .map(|day| {
                    DailyTotal::new(
                        day,
                        core_counts(
                            0,
                            if offsets.iter().any(|&offset| day == previous(offset)) {
                                210
                            } else {
                                0
                            },
                        ),
                    )
                })
                .collect(),
        };
        let today_tokens = BTreeMap::from([
            (
                Tool::Codex,
                Tokens {
                    input: 280,
                    ..Default::default()
                },
            ),
            (
                Tool::Claude,
                Tokens {
                    input: 210,
                    ..Default::default()
                },
            ),
        ]);
        let snapshot = Snapshot {
            day: today,
            total: 490,
            tools: today_tokens,
            sessions: Vec::new(),
        };
        let model_report = || ModelReport {
            unsorted: Default::default(),
            day: today,
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
            timing: None,
        };
        let mut overview = BTreeMap::from([(
            today,
            OverviewDay {
                parts: [0; 4],
                tokens: core_counts(280, 210),
                counts: OverviewCounts {
                    messages: Some(3),
                    active_ms: Some(480_004),
                },
            },
        )]);
        for date in offsets
            .into_iter()
            .map(previous)
            .filter(|&date| date >= window_start(today))
        {
            overview.insert(
                date,
                OverviewDay {
                    parts: [0; 4],
                    tokens: core_counts(0, 210),
                    counts: OverviewCounts {
                        messages: Some(1),
                        active_ms: Some(0),
                    },
                },
            );
        }
        let recent = RecentModelReports {
            graph_matched: true,
            ranges: Vec::new(),
            today: ModelReport {
                unsorted: Default::default(),
                tools: snapshot
                    .tools
                    .iter()
                    .map(|(&tool, &tokens)| {
                        (
                            tool,
                            ModelUsage {
                                tokens,
                                ..Default::default()
                            },
                        )
                    })
                    .collect(),
                ..model_report()
            },
            month: model_report(),
            overview,
        };
        let usage = UsageView::current(today, Some(&snapshot), Some(&history), Some(&recent), None);
        let fresh = || super::super::export::Freshness {
            snapshot: true,
            history: true,
            recent: true,
            lifetime: false,
        };
        crate::calendar::set_week_start(chrono::Weekday::Sun);
        for (period, tokens, messages, active_ms) in [
            (Period::Yesterday, 210, 1, 0),
            (Period::Week, 490, 3, 480_004),
            (Period::Last7, 910, 5, 480_004),
            (Period::Last30, 1540, 8, 480_004),
            (Period::Month, 700, 4, 480_004),
        ] {
            let (days, range) = usage.selected_range(period);
            assert_eq!(range.totals.unwrap().iter().sum::<u128>(), tokens);
            assert_eq!(
                overview_metrics(usage, period, &days, fresh(), period == Period::Month, None),
                OverviewCounts {
                    messages: Some(messages),
                    active_ms: Some(active_ms)
                }
            );
        }
        crate::calendar::set_week_start(chrono::Weekday::Mon);
        let (days, _) = usage.selected_range(Period::Last30);
        for readiness in [
            super::super::export::Freshness {
                snapshot: false,
                ..fresh()
            },
            super::super::export::Freshness {
                history: false,
                ..fresh()
            },
            super::super::export::Freshness {
                recent: false,
                ..fresh()
            },
        ] {
            assert_eq!(
                overview_metrics(usage, Period::Last30, &days, readiness, false, None),
                OverviewCounts::default(),
            );
        }
        assert_eq!(
            overview_metrics(usage, Period::AllTime, &days, fresh(), false, None),
            OverviewCounts::default(),
        );
    }

    #[test]
    fn overview_card_keeps_active_time_and_message_counts_visible() {
        for (tokens, messages) in [(490_u128, 3_u64), (700, 4)] {
            let metrics = OverviewCounts {
                messages: Some(messages),
                active_ms: Some(480_004),
            };
            for theme in [egui::ThemePreference::Light, egui::ThemePreference::Dark] {
                for width in [340.0, 900.0] {
                    let ctx = egui::Context::default();
                    ctx.set_theme(theme);
                    let viewport =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 390.0));
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(viewport),
                            ..Default::default()
                        },
                        |ui| {
                            usage_card(
                                ui,
                                Some((Some(tokens), "—")),
                                &Ribbon::new(None, None, None),
                                metrics,
                                0,
                            )
                        },
                    );
                    output.textures_delta.clear();
                    for label in [
                        "Active time",
                        "8m",
                        "Messages",
                        &messages.to_string(),
                        &tokens.to_string(),
                    ] {
                        assert!(
                            output.shapes.iter().any(|draw| {
                                matches!(&draw.shape, egui::epaint::Shape::Text(text)
                                if text.galley.text() == label
                                && viewport.intersect(draw.clip_rect).contains_rect(
                                    text.galley.rect.translate(text.pos.to_vec2())
                                ))
                            }),
                            "{label} in {theme:?} at {width} points"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cache_hit_excludes_output_and_hides_when_only_output_exists() {
        assert_eq!(
            super::super::dashboard_ribbon::cache_share([130, 92, 8, 60]),
            Some(40)
        );
        assert_eq!(
            super::super::dashboard_ribbon::cache_share([0, 0, 0, 60]),
            None
        );
    }

    #[test]
    fn overview_tool_flow_reconciles_each_tool_and_day_before_combining_models() {
        let first = chrono::NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let second = first.succ_opt().unwrap();
        let days = [
            ChartDay {
                other_tokens: 0,
                date: first,
                tokens: Some(crate::usage::core_counts(240, 290)),
            },
            ChartDay {
                other_tokens: 0,
                date: second,
                tokens: Some(crate::usage::core_counts(60, 90)),
            },
        ];
        let report = ModelTrends {
            first,
            through: second,
            days: BTreeMap::from([
                (
                    first,
                    BTreeMap::from([
                        (Tool::Codex, BTreeMap::from([("gpt-5.4".into(), 240)])),
                        (
                            Tool::Claude,
                            BTreeMap::from([("claude-sonnet-4-6".into(), 290)]),
                        ),
                    ]),
                ),
                (
                    second,
                    BTreeMap::from([
                        (Tool::Codex, BTreeMap::from([("gpt-5.4".into(), 80)])),
                        (Tool::Claude, BTreeMap::from([("gpt-5.4".into(), 60)])),
                    ]),
                ),
            ]),
            pricing: None,
            pricing_error: None,
        };
        let yesterday = ToolFlow::new(&days[..1], Some(&report));
        assert_eq!(
            yesterday.models(None),
            BTreeMap::from([("claude-sonnet-4-6", 290), ("gpt-5.4", 240)])
        );
        let week = ToolFlow::new(&days, Some(&report));
        assert_eq!(
            week.models(Some(Tool::Codex)),
            BTreeMap::from([("gpt-5.4", 240), (model_chart::UNAVAILABLE, 60)])
        );
        assert_eq!(
            week.models(None),
            BTreeMap::from([
                ("claude-sonnet-4-6", 290),
                ("gpt-5.4", 300),
                (model_chart::UNAVAILABLE, 90),
            ])
        );
        let retained_totals = ToolFlow::new(&days, None);
        assert_eq!(
            retained_totals.models(None),
            BTreeMap::from([(model_chart::UNAVAILABLE, 680)])
        );
    }

    #[test]
    fn workspaces_are_selected_by_key_even_when_names_match() {
        let first = Project::new(Some("first".into()), "Shared name".into());
        let second = Project::new(Some("second".into()), "Shared name".into());
        let rows = [first, second];
        assert_eq!(
            selected_project(&rows, Some("second")).and_then(|p| p.key.as_deref()),
            Some("second")
        );
        assert_eq!(
            selected_project(&rows, Some("unknown")).and_then(|p| p.key.as_deref()),
            Some("first")
        );
    }
}
mod lower_band;
mod velocity;

#[cfg(test)]
mod stage_tests;
