use super::appearance::Palette;
use super::{
    DashboardTab, Page, Period, ProjectRange, TrayApp, UsageView, data_card, estimated_cost,
    format_rate, home,
};
use crate::desktop_locale::{self, Text};
use crate::desktop_ui::compact_tokens;
use crate::projects::{Project, ProjectReport};
use crate::session_activity::State;
use crate::usage::{ByTool, HomeSession, Tokens, Tool};
use chrono::{Local, Utc};
use eframe::egui::{self, RichText, Ui};
use std::cmp::Reverse;
use std::time::Instant;

const RANGES: [(Period, &str); 7] = [
    (Period::Today, "DAY"),
    (Period::Yesterday, "YDAY"),
    (Period::Week, "WEEK"),
    (Period::Last7, "7D"),
    (Period::Last30, "30D"),
    (Period::Month, "MONTH"),
    (Period::AllTime, "TOTAL"),
];

#[derive(Default)]
pub(super) struct Overview {
    project: Option<String>,
    burn: bool,
    device_collapsed: bool,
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

pub(super) fn ranges(ui: &mut Ui, period: &mut Period) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (value, label) in RANGES {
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
            (DashboardTab::Projects, Text::Projects),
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

impl TrayApp {
    pub(super) fn dashboard_overview(&mut self, ui: &mut Ui) {
        if !self.dashboard_inline_header(ui) {
            ranges(ui, &mut self.dashboard_overview_period);
        }
        self.sync_detail_visibility(ui.ctx());
        let period = self.dashboard_overview_period;
        let range = project_range(period);
        let today = Local::now().date_naive();
        let usage = UsageView::current(
            today,
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let range_usage = match period {
            Period::Today | Period::AllTime => usage.range(period, None),
            period => usage.selected_range(period).1,
        };
        let totals = range_usage.totals.as_ref().map(|total| total.iter().sum());
        let snapshot = usage.snapshot.filter(|_| period == Period::Today);
        let report = self
            .project_view
            .report
            .as_deref()
            .filter(|r| r.day == today && Some(r.range) == range);
        let report_matches =
            report.is_some_and(|report| Some(&report.totals) == range_usage.totals.as_ref());
        let parts = snapshot.map(|s| token_parts(s.tools.values())).or_else(|| {
            report
                .filter(|_| report_matches)
                .map(|report| token_parts(report.rows.iter().map(|row| &row.tokens)))
        });
        let cost = range_usage.pricing.map(|pricing| {
            estimated_cost(
                pricing,
                self.currency.display(),
                desktop_locale::language(ui),
            )
        });
        let now = Instant::now();
        let reading = self.live_rate.reading(now);
        if let Some(rate) = reading {
            ui.ctx()
                .request_repaint_after(rate.expires.saturating_duration_since(now));
        }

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
        let mut open = None;
        let mut open_limits = false;
        egui::ScrollArea::vertical()
            .id_salt("dashboard-overview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let hero = |ui: &mut Ui| {
                    usage_card(
                        ui,
                        totals,
                        cost.as_ref(),
                        parts,
                        range_usage.totals.as_ref(),
                    );
                };
                let mut velocity = |ui: &mut Ui| {
                    velocity_card(
                        ui,
                        &mut self.overview.burn,
                        reading,
                        self.live_rate.sampled(),
                        running,
                    );
                };
                let wide = ui.available_width() > 930.0;
                if wide {
                    overview_columns(ui, hero, velocity);
                } else {
                    hero(ui);
                    ui.add_space(14.0);
                    velocity(ui);
                }
                ui.add_space(14.0);
                let status = if range.is_none() {
                    Some("Project drill-down is available for Day, 7D, 30D, Month, and Total.")
                } else if self.project_view.loading && !report_matches {
                    Some("Reading workspace usage…")
                } else if let Some(error) = self.project_view.error {
                    Some(error)
                } else if report.is_some() && !report_matches {
                    Some("Workspaces cover the available source logs.")
                } else {
                    None
                };
                let mut topology = |ui: &mut Ui| {
                    data_card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        open =
                            self.overview
                                .topology(ui, report, totals, &self.home_sessions, status);
                    });
                };
                if wide {
                    overview_columns(ui, topology, |ui| {
                        data_card(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            open_limits = home::limits(ui, self.quota);
                        });
                    });
                } else {
                    topology(ui);
                }
            });
        self.report_live_rate(reading);
        if let Some((tool, id)) = open {
            self.session_view.open_from_home(Some((tool, id)));
            self.hub_receiver.local_sessions();
            self.set_page(Page::Sessions, ui.ctx());
        } else if open_limits {
            self.set_page(Page::CodexLimits, ui.ctx());
        }
    }

    pub(super) fn dashboard_inline_header(&self, ui: &Ui) -> bool {
        ui.ctx().viewport_rect().width() >= 780.0
    }
}

fn overview_columns(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let width = ui.available_width() - 14.0;
    let left_width = width * 0.66;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let layout = egui::Layout::top_down(egui::Align::Min);
        ui.allocate_ui_with_layout(egui::vec2(left_width, 0.0), layout, left);
        ui.allocate_ui_with_layout(egui::vec2(width - left_width, 0.0), layout, right);
    });
}

fn token_parts<'a>(tokens: impl IntoIterator<Item = &'a Tokens>) -> [u128; 4] {
    tokens.into_iter().fold([0; 4], |mut parts, row| {
        parts[0] += u128::from(row.input);
        parts[1] += u128::from(row.cache_read);
        parts[2] += u128::from(row.cache_write);
        parts[3] += u128::from(row.output) + u128::from(row.reasoning);
        parts
    })
}

fn cache_share([input, read, write, _]: [u128; 4]) -> Option<u128> {
    let base = input + read + write;
    (base != 0).then(|| (read * 100 + base / 2) / base)
}

fn usage_card(
    ui: &mut Ui,
    total: Option<u128>,
    cost: Option<&(String, u128)>,
    parts: Option<[u128; 4]>,
    by_tool: Option<&ByTool<u128>>,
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
            metric(ui, "Active time", "—");
            metric(ui, "Messages", "—");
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
        if let Some(parts) = parts {
            ui.add_space(5.0);
            anatomy(ui, parts, by_tool, palette);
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

fn anatomy(ui: &mut Ui, parts: [u128; 4], by_tool: Option<&ByTool<u128>>, palette: Palette) {
    let colors = [
        egui::Color32::from_rgb(115, 189, 245),
        egui::Color32::from_rgb(183, 234, 212),
        egui::Color32::from_rgb(179, 148, 244),
        palette.claude,
    ];
    let mut tools: Vec<_> = by_tool
        .into_iter()
        .flat_map(|counts| Tool::ALL.into_iter().zip(counts))
        .filter(|(_, total)| **total > 0)
        .collect();
    tools.sort_by_key(|(_, total)| Reverse(**total));
    tools.truncate(8);
    let sum = tools.iter().map(|(_, total)| **total).sum::<u128>().max(1);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
    let mut x = rect.left();
    for (tool, amount) in tools {
        let end = x + rect.width() * (*amount as f32 / sum as f32);
        let segment =
            egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(end, rect.bottom()));
        ui.painter()
            .rect_filled(segment, 1.0, palette.tool_color(tool));
        ui.interact(
            segment,
            ui.scope_id().with(("overview-ribbon", tool.index())),
            egui::Sense::hover(),
        )
        .on_hover_text(format!("{} · {}", tool.name(), compact_tokens(*amount)));
        x = end;
    }
    let language = desktop_locale::language(ui);
    let labels = |ui: &mut Ui| {
        for ((label, amount), color) in ["Input", "Cache read", "Cache write", "Output"]
            .into_iter()
            .zip(parts)
            .zip(colors)
        {
            let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
            ui.painter().rect_filled(dot, 2.0, color);
            ui.small(format!("{label} {}", compact_tokens(amount)))
                .on_hover_text(language.count(amount));
        }
    };
    let cache = |ui: &mut Ui| {
        if let Some(value) = cache_share(parts) {
            ui.small(RichText::new(format!("Cache hit {value}%")).color(palette.secondary));
        }
    };
    if ui.available_width() > 510.0 {
        ui.horizontal(|ui| {
            labels(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), cache);
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            labels(ui);
            cache(ui);
        });
    }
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

impl Overview {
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
    fn cache_hit_excludes_output_and_hides_when_only_output_exists() {
        assert_eq!(cache_share([130, 92, 8, 60]), Some(40));
        assert_eq!(cache_share([0, 0, 0, 60]), None);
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
