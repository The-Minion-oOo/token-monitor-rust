use super::{Period, currency, detail_tokens};
use crate::desktop_locale::{self, Text};
use crate::session_activity::State;
use crate::usage::{ByTool, HomeSession, SessionCost, Tool, WorkReport};
use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText, Ui};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;

const ROW_LIMIT: usize = 12;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    All,
    Running,
    Workspaces,
    Devices,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Detail {
    Workspace(Option<String>),
    Device,
}

#[derive(Default)]
pub(super) struct View {
    mode: Mode,
    detail: Option<Detail>,
    period: Option<Period>,
    opener: Option<egui::Id>,
    focus_close: bool,
}

pub(super) struct Data<'a> {
    pub(super) report: Option<&'a WorkReport>,
    pub(super) error: bool,
    pub(super) totals: Option<ByTool<u128>>,
    pub(super) range_cost: Option<(f64, u128, u128)>,
    pub(super) live: &'a [HomeSession],
    pub(super) now: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Evidence {
    tokens: u128,
    session_count: usize,
    workspace_count: usize,
    sessions: Vec<(Tool, u64, f64, u64)>,
    workspaces: Vec<(u64, usize)>,
}

impl Evidence {
    pub(super) fn from_report(
        report: &WorkReport,
        live: &[HomeSession],
        now: DateTime<Utc>,
    ) -> Self {
        let (rows, session_count) = ranked(report, live, now, false, ROW_LIMIT);
        Self {
            tokens: report.projects.totals.into_iter().sum(),
            session_count,
            workspace_count: report.projects.rows.len(),
            sessions: rows
                .into_iter()
                .map(|(row, _)| {
                    let session = &row.session;
                    (
                        session.tool,
                        session.total(),
                        session.local_cost.usd,
                        session.local_cost.unpriced,
                    )
                })
                .collect(),
            workspaces: report
                .projects
                .rows
                .iter()
                .take(ROW_LIMIT)
                .map(|row| (row.tokens.total(), row.session_count()))
                .collect(),
        }
    }
}

impl View {
    pub(super) fn open_flow_detail(&mut self, period: Period, detail: Detail, opener: egui::Id) {
        self.period = Some(period);
        self.select(detail, opener);
    }

    pub(super) fn clear(&mut self) {
        self.detail = None;
        self.opener = None;
        self.focus_close = false;
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        period: Period,
        data: Data<'_>,
        display: currency::Display,
    ) -> Option<(Tool, String)> {
        if self.period != Some(period) {
            self.clear();
            self.period = Some(period);
        }
        let language = desktop_locale::language(ui);
        let heading = match self.mode {
            Mode::All | Mode::Running => Text::Sessions,
            Mode::Workspaces => Text::DashboardWorkspaces,
            Mode::Devices => Text::DashboardDevices,
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(language.text(heading));
            for (mode, label) in [
                (Mode::All, Text::DashboardAttributionAll),
                (Mode::Running, Text::DashboardWorkRunning),
                (Mode::Workspaces, Text::DashboardWorkspaces),
                (Mode::Devices, Text::DashboardDevices),
            ] {
                if ui
                    .selectable_value(&mut self.mode, mode, language.text(label))
                    .changed()
                {
                    self.clear();
                }
            }
        });

        let total = data.totals.map(|rows| rows.into_iter().sum());
        let report = data.report;
        if self.mode == Mode::Devices {
            let label = language.text(Text::DashboardThisDevice);
            let amount = total.map_or_else(
                || "—".to_owned(),
                |total| detail_tokens::Mode::read(ui).compact_count(total, language),
            );
            let row = ui.button(format!("{label} · {amount}"));
            if row.clicked() {
                self.select(Detail::Device, row.id);
            }
        } else if let Some(report) = report {
            if data.totals != Some(report.projects.totals) {
                ui.small(language.text(Text::DashboardHistoryScope));
            }
            match self.mode {
                Mode::All | Mode::Running => {
                    if let Some(open) =
                        sessions(ui, report, &data, display, self.mode == Mode::Running)
                    {
                        return Some(open);
                    }
                }
                Mode::Workspaces => {
                    if report.projects.rows.is_empty() {
                        ui.small(language.text(missing_rows(&data, report)));
                    }
                    for project in report.projects.rows.iter().take(ROW_LIMIT) {
                        let id = ui.make_persistent_id(("work-workspace", &project.key));
                        let row = ui
                            .scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                                let label = row_label(
                                    ui,
                                    &project.name,
                                    project.tokens.total().into(),
                                    &project.cost,
                                    display,
                                );
                                ui.button(label)
                            })
                            .inner;
                        if row.clicked() {
                            self.select(Detail::Workspace(project.key.clone()), row.id);
                        }
                    }
                }
                Mode::Devices => {}
            }
        } else {
            ui.small(language.text(if data.error {
                Text::UsageUnavailable
            } else {
                Text::CollectingUsage
            }));
        }
        self.draw_detail(ui, &data, display)
    }

    fn select(&mut self, detail: Detail, opener: egui::Id) {
        self.detail = Some(detail);
        self.opener = Some(opener);
        self.focus_close = true;
    }

    fn dismiss(&mut self, ui: &Ui) {
        if let Some(opener) = self.opener {
            ui.memory_mut(|memory| memory.request_focus(opener));
            ui.ctx().request_repaint();
        }
        self.clear();
    }

    fn draw_detail(
        &mut self,
        ui: &Ui,
        data: &Data<'_>,
        display: currency::Display,
    ) -> Option<(Tool, String)> {
        let detail = self.detail.as_ref()?;
        let language = desktop_locale::language(ui);
        let project = match detail {
            Detail::Workspace(key) => data.report.and_then(|report| {
                report
                    .projects
                    .rows
                    .iter()
                    .enumerate()
                    .find(|(_, project)| &project.key == key)
                    .map(|(index, project)| (report, index, project))
            }),
            Detail::Device => None,
        };
        if matches!(detail, Detail::Workspace(_)) && project.is_none() {
            self.dismiss(ui);
            return None;
        }
        let modal_id = ui.make_persistent_id("dashboard-work-detail");
        let viewport = ui.ctx().content_rect();
        let width = (viewport.width() - 52.0).clamp(100.0, 386.0);
        let height = (viewport.height() - 110.0).max(80.0);
        let focus_close = std::mem::take(&mut self.focus_close);
        let modal = egui::Modal::new(modal_id)
            .area(
                egui::Modal::default_area(modal_id)
                    .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-14.0, 48.0)),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width(width);
                let close = ui.button(language.text(Text::DashboardActivityClose));
                if focus_close {
                    close.request_focus();
                }
                if close.clicked() {
                    ui.close();
                }
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        if let Some((report, index, project)) = project {
                            ui.heading(&project.name);
                            ui.label(row_label(
                                ui,
                                language.text(Text::Tokens),
                                project.tokens.total().into(),
                                &project.cost,
                                display,
                            ));
                            for row in report.related_sessions(index) {
                                let tool = row.session.tool;
                                let id = &row.session.id;
                                let stable =
                                    ui.make_persistent_id(("work-project-session", tool.id(), id));
                                let click = ui
                                    .scope_builder(egui::UiBuilder::new().scope_id(stable), |ui| {
                                        ui.button(&row.title)
                                    })
                                    .inner;
                                if click.clicked() {
                                    return Some((tool, id.clone()));
                                }
                            }
                        } else {
                            ui.heading(language.text(Text::DashboardThisDevice));
                            if let Some((cost, amount, unpriced)) = data.range_cost {
                                ui.label(display.localized_cost(language, cost, amount, unpriced));
                            }
                            for (tool, tokens) in Tool::ALL
                                .into_iter()
                                .zip(data.totals.into_iter().flatten())
                                .filter(|(_, tokens)| *tokens > 0)
                            {
                                ui.label(format!("{} · {}", tool.name(), language.count(tokens)));
                            }
                        }
                        None
                    })
                    .inner
            });
        if modal.should_close() || modal.inner.is_some() {
            self.dismiss(ui);
        }
        modal.inner
    }
}

fn row_label(
    ui: &Ui,
    name: &str,
    total: u128,
    cost: &SessionCost,
    display: currency::Display,
) -> String {
    let language = desktop_locale::language(ui);
    let total_label = detail_tokens::Mode::read(ui).compact_count(total, language);
    let cost = if cost.usd == 0.0 && cost.unpriced > 0 {
        "—".to_owned()
    } else {
        display.dashboard_cost(language, cost.usd)
    };
    format!("{name} · {total_label} · {cost}")
}

fn sessions(
    ui: &mut Ui,
    report: &WorkReport,
    data: &Data<'_>,
    display: currency::Display,
    running_only: bool,
) -> Option<(Tool, String)> {
    let (rows, count) = ranked(report, data.live, data.now, running_only, ROW_LIMIT);
    let language = desktop_locale::language(ui);
    if rows.is_empty() {
        ui.small(language.text(if running_only {
            Text::DashboardNoRunning
        } else {
            missing_rows(data, report)
        }));
    } else {
        ui.small(language.count(count as u128));
    }
    for (row, state) in rows {
        let session = &row.session;
        let label = row_label(
            ui,
            &row.title,
            session.total().into(),
            &session.local_cost,
            display,
        );
        let id = ui.make_persistent_id(("work-session", session.tool.id(), &session.id));
        let clicked = ui
            .scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                let text = if state == State::Idle {
                    session.provider_name().to_owned()
                } else {
                    let status = if state == State::Waiting {
                        Text::DashboardWorkWaiting
                    } else {
                        Text::DashboardWorkRunning
                    };
                    format!("{} · {}", session.provider_name(), language.text(status))
                };
                let response = ui.add(egui::Button::new(RichText::new(label)).truncate());
                ui.small(text);
                response.clicked()
            })
            .inner;
        if clicked {
            return Some((session.tool, session.id.clone()));
        }
    }
    None
}

fn missing_rows(data: &Data<'_>, report: &WorkReport) -> Text {
    if data.totals == Some(report.projects.totals) {
        Text::DashboardActivityMissing
    } else {
        Text::UsageUnavailable
    }
}

pub(super) fn ranked<'a>(
    report: &'a WorkReport,
    live: &[HomeSession],
    now: DateTime<Utc>,
    running_only: bool,
    limit: usize,
) -> (Vec<(&'a crate::usage::WorkSessionRow, State)>, usize) {
    let live: BTreeMap<_, _> = live
        .iter()
        .map(|row| ((row.key.0, row.key.1.as_str()), row.state(now)))
        .collect();
    let mut rows: Vec<_> = report
        .sessions
        .iter()
        .filter_map(|row| {
            let session = &row.session;
            let state = live
                .get(&(session.tool, session.id.as_str()))
                .copied()
                .unwrap_or(State::Idle);
            (!running_only || state != State::Idle).then_some((row, state))
        })
        .collect();
    let count = rows.len();
    let sort = |(row, state): &(&crate::usage::WorkSessionRow, State)| {
        let state = match state {
            State::Running => 0,
            State::Waiting => 1,
            State::Idle => 2,
        };
        (
            state,
            Reverse(row.session.last_active_ms),
            Reverse(row.session.total()),
        )
    };
    let compare = |a: &_, b: &_| {
        sort(a)
            .cmp(&sort(b))
            .then_with(|| a.0.title.cmp(&b.0.title))
            .then_with(|| {
                (a.0.session.tool, &a.0.session.id).cmp(&(b.0.session.tool, &b.0.session.id))
            })
    };
    if rows.len() > limit {
        rows.select_nth_unstable_by(limit, compare);
        rows.truncate(limit);
    }
    rows.sort_unstable_by(compare);
    (rows, count)
}
