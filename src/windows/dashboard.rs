use super::activity_stage::{self, Metric, Stage};
use super::appearance::Palette;
use super::dashboard_attribution;
use super::dashboard_flow;
use super::dashboard_history_summary::Summary;
use super::dashboard_limits;
use super::dashboard_ribbon::{Ribbon, RibbonGrouping, RibbonSlice};
use super::{
    ChartDay, DashboardTab, Page, Period, ProjectRange, TrayApp, UsageView, currency,
    dashboard_work, data_card, format_rate, home, model_chart,
};
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_ui::compact_tokens;
use crate::hub::history::dashboard::DerivedRange;
use crate::projects::{Project, ProjectReport};
use crate::session_activity::State;
use crate::session_history::SessionRange;
use crate::usage::{
    ByTool, HomeSession, ModelTrends, OverviewCounts, RecentModelReports, Tokens, Tool,
    dashboard_token_parts,
};
use chrono::{Local, Utc};
use eframe::egui::{self, RichText, Ui};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

pub(super) use lower_band::LayoutEvidence as LowerBandLayout;

#[derive(Default)]
pub(super) struct Overview {
    project: Option<String>,
    flow_tool: Option<Tool>,
    burn: bool,
    device_collapsed: bool,
    reported_metrics: Option<(Period, Option<u128>, OverviewCounts)>,
    reported_velocity: Option<(bool, usize, bool)>,
    reported_limits: Option<dashboard_limits::Presentation>,
    reported_ribbon: Option<(Period, RibbonGrouping, Vec<RibbonSlice>)>,
    reported_summary: Option<Summary>,
    reported_attribution: Option<(Period, dashboard_attribution::Frame)>,
    attribution: dashboard_attribution::View,
    work: dashboard_work::View,
    reported_work: Option<(Period, dashboard_work::Evidence)>,
    reported_lower_band: Option<(Period, LowerBandLayout)>,
    flow: dashboard_flow::View,
    reported_flow: Option<(Period, dashboard_flow::Evidence)>,
    activity: activity_stage::View,
    requested_stage: Option<Stage>,
    requested_metric: Option<Metric>,
}

impl Overview {
    pub(super) fn activity_request(&mut self) -> (Option<Stage>, Option<Metric>) {
        (self.requested_stage.take(), self.requested_metric.take())
    }

    pub(super) fn pick_activity(&mut self, day: Option<chrono::NaiveDate>) {
        self.activity.benchmark_pick(day);
    }

    pub(super) fn close_activity(&mut self) {
        self.activity.leave();
    }

    pub(super) fn close_attribution(&mut self) {
        self.attribution.close_detail();
    }

    pub(super) fn close_work(&mut self) {
        self.work.clear();
    }

    pub(super) fn close_flow(&mut self) {
        self.flow.clear();
    }

    pub(super) fn skyline_command(&mut self, command: activity_stage::skyline::Control) {
        self.activity.benchmark_skyline(command);
    }

    fn stage_controls(&mut self, ui: &mut Ui, stage: Stage, metric: Metric) {
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [
                (Stage::Flow, Text::DashboardActivityFlow),
                (Stage::Activity3d, Text::DashboardActivity3d),
                (Stage::Activity2d, Text::DashboardActivity2d),
            ] {
                if ui
                    .selectable_label(value == stage, desktop_locale::text(ui, label))
                    .clicked()
                {
                    self.requested_stage = Some(value);
                }
            }
            if stage.is_activity() {
                ui.separator();
                for (value, label) in [
                    (Metric::Tokens, Text::DashboardActivityTokens),
                    (Metric::Cost, Text::DashboardActivityCost),
                ] {
                    if ui
                        .selectable_label(value == metric, desktop_locale::text(ui, label))
                        .clicked()
                    {
                        self.requested_metric = Some(value);
                    }
                }
            }
        });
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

pub(super) fn inline_header(ui: &Ui) -> bool {
    ui.ctx().viewport_rect().width() >= 780.0
}

pub(super) fn ranges(ui: &mut Ui, period: &mut Period) {
    draw_range_buttons(
        ui,
        period,
        &super::dashboard_dates::ORDER,
        Language::English,
    );
}

pub(super) fn draw_range_buttons(
    ui: &mut Ui,
    period: &mut Period,
    order: &[Period],
    language: Language,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for &value in order {
            let label = super::dashboard_dates::label(value, language);
            ui.selectable_value(period, value, RichText::new(label).size(11.0));
        }
    });
}

pub(super) fn tabs(ui: &mut Ui, tab: &mut DashboardTab) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (value, label) in [
            (DashboardTab::Overview, Text::Overview),
            (DashboardTab::Trends, Text::Trends),
            (DashboardTab::Activity, Text::Activity),
        ] {
            ui.selectable_value(
                tab,
                value,
                RichText::new(desktop_locale::text(ui, label)).size(11.0),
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
}

impl TrayApp {
    pub(super) fn dashboard_overview(&mut self, ui: &mut Ui) {
        if !inline_header(ui) {
            ranges(ui, &mut self.dashboard_overview_period);
        }
        self.sync_detail_visibility(ui.ctx());
        let mut overview = std::mem::take(&mut self.overview);
        let details = self.primary_overview_details();
        let open = self.draw_dashboard_overview(
            ui,
            &mut overview,
            self.dashboard_overview_period,
            details,
        );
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
                self.session_view.open_from_home(Some((tool, id)));
                self.session_view.range = range;
                self.hub_receiver.local_sessions();
                self.set_page(Page::Sessions, ctx);
                if already_watching {
                    self.refresh_detail();
                }
            }
            Some(Destination::Limits) => self.set_page(Page::CodexLimits, ctx),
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
            .draw(ui, overview, self.benchmark, None, None, Default::default())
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
        let cost = dashboard_price(&range_usage);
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
            parts,
            separate_parts,
            days,
            model_report: model_report.cloned(),
            projects: report.cloned(),
            status,
            cost,
            currency: self.currency.display(),
            reading: self.live_rate.reading(Instant::now()),
            sampled: self.live_rate.sampled(),
            home_sessions: Arc::clone(&self.home_sessions),
            quota: self.quota,
            history_summary,
            attribution,
            activity: None,
            work: None,
            work_error: false,
        }
    }

    pub(super) fn dashboard_device_accounting(
        &self,
        period: Period,
        derived: Option<DerivedRange>,
    ) -> super::dashboard_window::DeviceUsage {
        let (usage, days, mut range) = self.dashboard_range_usage(period, derived);
        if let Some(derived) = derived {
            range.pricing = usage.gated_pricing(
                usage
                    .recent
                    .and_then(|recent| dashboard_history_report(recent, derived)),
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
        super::dashboard_window::DeviceUsage::from_local(
            totals,
            dashboard_price(&range),
            parts,
            range.totals,
        )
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
            let range = usage.range(period, super::range_totals(&days));
            (days, range)
        } else {
            match period {
                Period::Today | Period::AllTime => (Vec::new(), usage.range(period, None)),
                period => usage.selected_range(period),
            }
        };
        (usage, days, range)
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
            _ => range_token_parts(usage, days, freshness, &self.retained_history_days),
        };
        token_anatomy(total, known)
    }
}

fn dashboard_history_report(
    recent: &RecentModelReports,
    derived: DerivedRange,
) -> Option<&crate::usage::ModelReport> {
    match derived {
        DerivedRange::Yesterday => recent.range(SessionRange::Yesterday),
        DerivedRange::Week => recent.dashboard_week.as_ref(),
        DerivedRange::Last7 => recent.range(SessionRange::Last7Days),
        DerivedRange::Last30 => recent.range(SessionRange::Last30Days),
    }
}

fn dashboard_price(range: &super::RangeUsage<'_>) -> Option<(f64, u128, u128)> {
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
    parts: Option<[u128; 4]>,
    separate_parts: Option<[u128; 5]>,
    days: Vec<ChartDay>,
    model_report: Option<Arc<ModelTrends>>,
    projects: Option<Arc<ProjectReport>>,
    status: Option<&'static str>,
    cost: Option<(f64, u128, u128)>,
    currency: currency::Display,
    reading: Option<crate::live_rate::Reading>,
    sampled: bool,
    home_sessions: Arc<[HomeSession]>,
    quota: Option<crate::tray_quota::Observation>,
    history_summary: Option<Summary>,
    attribution: Option<dashboard_attribution::Frame>,
    pub(super) activity: Option<Arc<activity_stage::Frame>>,
    pub(super) work: Option<Arc<crate::usage::WorkReport>>,
    pub(super) work_error: bool,
}

pub(super) fn same_report<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr)
}

impl PartialEq for ChartDay {
    fn eq(&self, other: &Self) -> bool {
        self.date == other.date && self.tokens == other.tokens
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
            parts,
            separate_parts,
            days,
            model_report,
            projects,
            status,
            cost,
            currency,
            reading,
            sampled,
            home_sessions,
            quota,
            history_summary,
            attribution,
            activity,
            work,
            work_error,
        } = other;
        self.period == *period
            && self.totals == *totals
            && self.by_tool == *by_tool
            && self.metrics == *metrics
            && self.parts == *parts
            && self.separate_parts == *separate_parts
            && self.days == *days
            && same_report(&self.model_report, model_report)
            && same_report(&self.projects, projects)
            && self.status == *status
            && self.cost == *cost
            && self.currency == *currency
            && self.reading == *reading
            && self.sampled == *sampled
            && self.home_sessions == *home_sessions
            && self.quota == *quota
            && self.history_summary == *history_summary
            && self.attribution == *attribution
            && same_report(&self.activity, activity)
            && same_report(&self.work, work)
            && self.work_error == *work_error
    }
}

impl OverviewFrame {
    pub(super) fn draw(
        &self,
        ui: &mut Ui,
        overview: &mut Overview,
        benchmark: bool,
        preferences: Option<super::dashboard_window::Preferences>,
        claude_quota: Option<super::codex_limits::claude::DashboardQuota>,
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
        let cost = self.cost.map(|(usd, total, unpriced)| {
            (
                self.currency
                    .localized_cost(desktop_locale::language(ui), usd, total, unpriced),
                unpriced,
            )
        });
        let now = Instant::now();
        let active_rate = self.reading.filter(|rate| rate.expires > now);
        let flow_is_current = dashboard_flow::shows_current_activity(period);
        let flow_stage = preferences.is_some_and(|prefs| prefs.activity_stage == Stage::Flow);
        let flow_needs_rate = flow_is_current && flow_stage;
        if let Some(rate) = active_rate.filter(|_| show_velocity || flow_needs_rate) {
            ui.ctx()
                .request_repaint_after(rate.expires.saturating_duration_since(now));
        }
        let reading = active_rate.filter(|_| show_velocity);

        let now = Utc::now();
        let running = self
            .home_sessions
            .iter()
            .filter(|row| row.state(now) == State::Running)
            .count();
        if let Some(expiry) = self
            .home_sessions
            .iter()
            .filter_map(|row| row.expires_after(now))
            .min()
        {
            ui.ctx().request_repaint_after(expiry);
        }
        let running_in_hero = if show_velocity { 0 } else { running };
        let velocity_state = (show_velocity, running_in_hero, reading.is_some());
        if benchmark && preferences.is_some() && overview.reported_velocity != Some(velocity_state)
        {
            overview.reported_velocity = Some(velocity_state);
            super::emit_benchmark(super::BenchmarkEvent::DashboardVelocity {
                visible: show_velocity,
                running_in_hero,
                has_rate: reading.is_some(),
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
        let mut work_open = None;
        let mut open_limits = false;
        egui::ScrollArea::vertical()
            .id_salt("dashboard-overview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let hero = |ui: &mut Ui| {
                    usage_card(ui, totals, cost.as_ref(), &ribbon, metrics, running_in_hero);
                };
                let mut velocity = |ui: &mut Ui| {
                    velocity_card(ui, &mut overview.burn, reading, self.sampled, running);
                };
                let wide = ui.available_width() > 930.0;
                let limits = preferences.map(|prefs| {
                    dashboard_limits::Panel::new(ui, self.quota, claude_quota, prefs, !wide)
                });
                if benchmark && let Some(panel) = &limits {
                    panel.report(&mut overview.reported_limits);
                }
                if !show_velocity {
                    hero(ui);
                } else if wide {
                    overview_columns(ui, 0.66, hero, velocity);
                } else {
                    hero(ui);
                    ui.add_space(14.0);
                    velocity(ui);
                }
                ui.add_space(14.0);
                let mut topology = |ui: &mut Ui| {
                    data_card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if let Some(preferences) = preferences {
                            let stage = preferences.activity_stage;
                            let metric = preferences.activity_metric.unwrap_or_default();
                            overview.stage_controls(ui, stage, metric);
                            if stage.is_activity() {
                                ui.strong(desktop_locale::text(ui, Text::DashboardActivityTitle));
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
                                    ui.small(desktop_locale::text(ui, Text::CollectingUsage));
                                }
                                return;
                            }
                            if let Some(attribution) = &self.attribution {
                                let data = dashboard_flow::Data {
                                    work: self.work.as_ref(),
                                    attribution,
                                    tokens: totals,
                                    price: self.cost,
                                    live: if flow_is_current {
                                        &self.home_sessions
                                    } else {
                                        &[]
                                    },
                                    now,
                                    rate: active_rate.filter(|_| flow_is_current),
                                    settings: preferences.flow,
                                    display: self.currency,
                                };
                                let (clicked, evidence) = egui::Frame::new()
                                    .inner_margin(egui::Margin::symmetric(7, 0))
                                    .show(ui, |ui| overview.flow.draw(ui, data, benchmark))
                                    .inner;
                                if let Some((key, opener)) = clicked {
                                    match key {
                                        dashboard_flow::Key::Device => {
                                            overview.work.open_flow_detail(
                                                period,
                                                dashboard_work::Detail::Device,
                                                opener,
                                            )
                                        }
                                        dashboard_flow::Key::Workspace(key) => {
                                            overview.work.open_flow_detail(
                                                period,
                                                dashboard_work::Detail::Workspace(key),
                                                opener,
                                            )
                                        }
                                        dashboard_flow::Key::Session(tool, id) => {
                                            work_open = Some((tool, id))
                                        }
                                        dashboard_flow::Key::Tool(tool) => {
                                            overview.attribution.open_flow_detail(
                                                dashboard_attribution::Key::Tool(tool),
                                                opener,
                                            )
                                        }
                                        dashboard_flow::Key::Model(model) => {
                                            overview.attribution.open_flow_detail(
                                                dashboard_attribution::Key::Model(model),
                                                opener,
                                            )
                                        }
                                        dashboard_flow::Key::Unclassified => (),
                                    }
                                }
                                if let Some(evidence) = evidence
                                    && overview.reported_flow.as_ref().is_none_or(
                                        |(previous, state)| {
                                            *previous != period || *state != evidence
                                        },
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
                    });
                };
                let mut draw_limits = |ui: &mut Ui| {
                    data_card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if let Some(panel) = &limits {
                            panel.draw(ui);
                        } else {
                            open_limits = home::limits(ui, self.quota, home::LimitDisplay::Default);
                        }
                    });
                };
                let split = show_limits
                    && if flow_stage {
                        ui.ctx().viewport_rect().width() > 960.0
                    } else {
                        wide
                    };
                let band = |ui: &mut Ui| {
                    if split {
                        let flow_ratio = 1.85 / (1.85 + 0.95);
                        overview_columns(
                            ui,
                            if flow_stage { flow_ratio } else { 0.66 },
                            topology,
                            draw_limits,
                        );
                    } else {
                        topology(ui);
                        if show_limits && limits.is_some() {
                            ui.add_space(14.0);
                            draw_limits(ui);
                        }
                    }
                };
                if flow_stage {
                    lower_band::centered(ui, band);
                } else {
                    band(ui);
                }
                let summary_bottom = if let Some(summary) = &self.history_summary {
                    ui.add_space(14.0);
                    lower_band::centered(ui, |ui| {
                        data_card(ui, |ui| summary.draw(ui, self.currency));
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
                    ui.add_space(14.0);
                    let work = &mut overview.work;
                    let attribution = &mut overview.attribution;
                    lower_band::centered(ui, |ui| {
                        let areas = lower_band::draw(
                            ui,
                            |ui| {
                                let data = dashboard_work::Data {
                                    report: self.work.as_deref(),
                                    error: self.work_error,
                                    totals: self.by_tool,
                                    range_cost: self.cost,
                                    live: &self.home_sessions,
                                    now,
                                };
                                work_open = work.draw(ui, period, data, self.currency);
                            },
                            |ui| {
                                if let Some(frame) = &self.attribution {
                                    attribution.draw(ui, frame, self.currency);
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
        work_open
            .map(|(tool, id)| Destination::Session(tool, id, period.session_range()))
            .or_else(|| {
                open.map(|(tool, id)| {
                    Destination::Session(tool, id, crate::session_history::SessionRange::AllDates)
                })
            })
            .or(open_limits.then_some(Destination::Limits))
    }
}

fn overview_columns(
    ui: &mut Ui,
    left_ratio: f32,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width() - 14.0;
    let left_width = width * left_ratio;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let layout = egui::Layout::top_down(egui::Align::Min);
        ui.allocate_ui_with_layout(egui::vec2(left_width, 0.0), layout, left);
        ui.allocate_ui_with_layout(egui::vec2(width - left_width, 0.0), layout, right);
    });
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

fn token_anatomy(total: u128, [input, read, write, output]: [u128; 4]) -> [u128; 5] {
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

fn overview_metrics(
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

pub(super) fn draw_device_usage(
    ui: &mut Ui,
    usage: super::dashboard_window::DeviceUsage,
    currency: currency::Display,
    grouping: RibbonGrouping,
) {
    let language = desktop_locale::language(ui);
    let cost = usage.price.map(|(usd, total, unpriced)| {
        (
            currency.localized_cost(language, usd, total, unpriced),
            unpriced,
        )
    });
    let ribbon = Ribbon::new(Some(grouping), usage.parts, usage.tools.as_ref());
    usage_card(
        ui,
        usage.tokens,
        cost.as_ref(),
        &ribbon,
        OverviewCounts::default(),
        0,
    );
    if usage.partial() {
        ui.small(language.text(Text::DashboardPartialDevices));
    } else if usage.tokens.is_none() {
        ui.small(language.text(Text::UsageUnavailable));
    }
}

fn usage_card(
    ui: &mut Ui,
    total: Option<u128>,
    cost: Option<&(String, u128)>,
    ribbon: &Ribbon,
    metrics: OverviewCounts,
    running: usize,
) {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    data_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.add_space(4.0);
        ui.label(
            RichText::new(language.text(Text::TotalTokens))
                .size(11.0)
                .color(palette.secondary),
        );
        let figures = |ui: &mut Ui| {
            let amount = total.map_or_else(|| "—".into(), |value| language.count(value));
            ui.label(RichText::new(amount).size(31.0).strong());
            if let Some(amount) = total.filter(|value| *value >= 1000) {
                ui.small(
                    RichText::new(format!("≈ {}", compact_tokens(amount))).color(palette.secondary),
                );
            }
            ui.small(
                RichText::new(cost.map_or("—", |value| value.0.as_str())).color(palette.secondary),
            );
        };
        let details = |ui: &mut Ui| {
            let active = metrics.active_ms.map_or_else(|| "—".into(), duration_label);
            let messages = metrics
                .messages
                .map_or_else(|| "—".into(), |count| language.count(count));
            metric(ui, "Active time", &active);
            metric(ui, "Messages", &messages);
        };
        if ui.available_width() < 480.0 {
            figures(ui);
            ui.horizontal_wrapped(details);
        } else {
            ui.horizontal(|ui| {
                ui.vertical(figures);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), details);
            });
        }
        if running > 0 {
            let active = language
                .text(Text::DashboardActiveCount)
                .replace("{count}", &language.count(running as u128));
            ui.small(RichText::new(active).color(palette.accent));
        }
        if !ribbon.is_empty() {
            ui.add_space(5.0);
            ribbon.draw(ui, palette);
        }
        ui.add_space(4.0);
    });
}

fn metric(ui: &mut Ui, label: &str, value: &str) {
    let palette = Palette::workspace(ui);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width().min(72.0), 37.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.strong(value);
            ui.small(RichText::new(label).color(palette.secondary));
        },
    );
}

fn velocity_card(
    ui: &mut Ui,
    burn: &mut bool,
    rate: Option<crate::live_rate::Reading>,
    sampled: bool,
    active: usize,
) {
    let palette = Palette::workspace(ui);
    data_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.set_min_height(140.0);
        ui.horizontal(|ui| {
            ui.small(RichText::new("LIVE VELOCITY").color(palette.secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let status = match (active, rate.is_some(), sampled) {
                    (active, _, _) if active > 0 => format!("{active} active"),
                    (_, true, _) => "Live".into(),
                    (_, false, true) => "Idle".into(),
                    _ => "No sample".into(),
                };
                ui.small(
                    RichText::new(status).color(if active > 0 || rate.is_some() {
                        palette.accent
                    } else {
                        palette.secondary
                    }),
                );
            });
        });
        ui.add_space(12.0);
        let (speed, consumption) = rate.map_or_else(
            || {
                let value = if sampled { "0" } else { "—" };
                (value.into(), value.into())
            },
            |value| {
                (
                    format_rate(value.tokens_per_second),
                    format_rate(value.tokens_per_minute),
                )
            },
        );
        let (primary, secondary, primary_unit, secondary_unit) = if *burn {
            (consumption, speed, "TPM", "tok/s")
        } else {
            (speed, consumption, "tok/s", "TPM")
        };
        if ui
            .add(
                egui::Button::new(RichText::new(format!("{primary} {primary_unit}")).size(21.0))
                    .frame(false),
            )
            .on_hover_text("Switch between output tokens per second and total tokens per minute")
            .clicked()
        {
            *burn = !*burn;
        }
        ui.small(RichText::new(format!("{secondary} {secondary_unit}")).color(palette.secondary));
        let (line, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 19.0), egui::Sense::hover());
        let left = if line.width() > 420.0 {
            line.center().x
        } else {
            line.left()
        };
        ui.painter().hline(
            left..=line.right(),
            line.center().y,
            (1.0, palette.secondary.gamma_multiply(0.16)),
        );
    });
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
        egui::ScrollArea::vertical()
            .id_salt("overview-flow-tools")
            .max_height(185.0)
            .show_rows(ui, 41.0, tools.len(), |ui, rows| {
                for (Reverse(tokens), tool) in tools[rows].iter().copied() {
                    let selected = self.flow_tool == Some(tool);
                    if flow_row(
                        ui,
                        tool.name(),
                        Some(&compact_tokens(tokens)),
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
        egui::ScrollArea::vertical()
            .id_salt("overview-flow-models")
            .max_height(185.0)
            .show_rows(ui, 41.0, models.len(), |ui, rows| {
                for (Reverse(tokens), model) in models[rows].iter().copied() {
                    flow_row(ui, model, Some(&compact_tokens(tokens)), false, false);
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
            ui.small(RichText::new(status).color(palette.secondary));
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
        if flow_row(
            ui,
            "This device",
            total.map(compact_tokens).as_deref(),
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
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(185.0)
            .show_rows(ui, 41.0, projects.len(), |ui, rows| {
                for project in &projects[rows] {
                    let key = project_key(project);
                    if flow_row(
                        ui,
                        &project.name,
                        Some(&compact_tokens(project.tokens.total())),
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
        .show_rows(ui, 41.0, project.session_count(), |ui, rows| {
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
        ui.small(RichText::new(label).color(palette.secondary));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.small(RichText::new(count.to_string()).color(palette.secondary));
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

    #[test]
    fn scoped_dashboard_ranges_select_their_own_pricing_reports() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let report = |offset| crate::usage::ModelReport {
            day: today + chrono::Days::new(offset),
            tools: Default::default(),
            models: Default::default(),
        };
        let mut recent = RecentModelReports {
            today: report(0),
            month: report(0),
            overview: Default::default(),
            ranges: vec![
                (SessionRange::Yesterday, report(1)),
                (SessionRange::ThisWeek, report(5)),
                (SessionRange::Last7Days, report(3)),
                (SessionRange::Last30Days, report(4)),
            ],
            dashboard_week: Some(report(2)),
            graph_matched: true,
        };

        for (range, offset) in [
            (DerivedRange::Yesterday, 1),
            (DerivedRange::Week, 2),
            (DerivedRange::Last7, 3),
            (DerivedRange::Last30, 4),
        ] {
            assert_eq!(
                dashboard_history_report(&recent, range).unwrap().day,
                report(offset).day
            );
        }

        recent.dashboard_week = None;
        assert!(dashboard_history_report(&recent, DerivedRange::Week).is_none());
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
            day: today,
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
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
            dashboard_week: None,
            graph_matched: true,
            today: blank_report(),
            month: blank_report(),
            overview,
            ranges: Vec::new(),
        };
        let usage = UsageView {
            today,
            snapshot: Some(&snapshot),
            history: None,
            recent: Some(&recent),
            lifetime: None,
        };
        let mut days = [
            ChartDay {
                date: retained,
                tokens: Some(core_counts(35, 0)),
            },
            ChartDay {
                date: earlier,
                tokens: Some(core_counts(50, 0)),
            },
            ChartDay {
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
            day: next,
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
        };
        let mut recent = RecentModelReports {
            dashboard_week: None,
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
            day: today,
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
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
            dashboard_week: None,
            graph_matched: true,
            ranges: Vec::new(),
            today: ModelReport {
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
                                Some(tokens),
                                None,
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
                date: first,
                tokens: Some(crate::usage::core_counts(240, 290)),
            },
            ChartDay {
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
