use super::appearance::Palette;
use super::{DashboardTab, Page, Period, ProjectRange, TrayApp, data_card};
use crate::desktop_locale::{self, Text};
use chrono::Local;
use eframe::egui::{self, RichText, Ui};

impl TrayApp {
    pub(super) fn dashboard_overview(&mut self, ui: &mut Ui) {
        let palette = Palette::workspace(ui);
        let language = desktop_locale::language(ui);
        ui.horizontal_wrapped(|ui| {
            for (range, label) in [
                (Period::Today, "Day"),
                (Period::Yesterday, "Yday"),
                (Period::Week, "Week"),
                (Period::Last7, "7D"),
                (Period::Last30, "30D"),
                (Period::Month, "Month"),
                (Period::AllTime, "Total"),
            ] {
                ui.selectable_value(&mut self.dashboard_overview_period, range, label);
            }
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .id_salt("dashboard-overview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let today = Local::now().date_naive();
                let snapshot = self
                    .snapshot
                    .as_ref()
                    .filter(|snapshot| snapshot.day == today);
                let sessions = snapshot.map(|snapshot| snapshot.sessions.len());
                let device_tokens = snapshot.map(|snapshot| snapshot.total);
                let project = self
                    .project_view
                    .report
                    .as_ref()
                    .filter(|report| report.day == today && report.range == ProjectRange::Today)
                    .and_then(|report| {
                        report
                            .rows
                            .first()
                            .map(|project| (project.name.clone(), report.rows.len()))
                    });
                data_card(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    self.period_total(ui, self.dashboard_overview_period);
                    if let Some(snapshot) =
                        snapshot.filter(|_| self.dashboard_overview_period == Period::Today)
                    {
                        let mut parts = [0u128; 4];
                        for tokens in snapshot.tools.values() {
                            for (sum, amount) in parts.iter_mut().zip([
                                tokens.input,
                                tokens.cache_read,
                                tokens.cache_write,
                                tokens.output,
                            ]) {
                                *sum += u128::from(amount);
                            }
                        }
                        let total = parts.iter().sum::<u128>().max(1) as f32;
                        let colors = [
                            palette.accent,
                            palette.model_colors[2],
                            palette.extra_model,
                            palette.claude,
                        ];
                        let (bar, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 6.0),
                            egui::Sense::hover(),
                        );
                        let mut x = bar.left();
                        for (amount, color) in parts.into_iter().zip(colors) {
                            let end = x + bar.width() * (amount as f32 / total);
                            ui.painter().rect_filled(
                                egui::Rect::from_min_max(
                                    egui::pos2(x, bar.top()),
                                    egui::pos2(end, bar.bottom()),
                                ),
                                0,
                                color,
                            );
                            x = end;
                        }
                        ui.horizontal_wrapped(|ui| {
                            for ((label, amount), color) in
                                ["Input", "Cache read", "Cache write", "Output"]
                                    .into_iter()
                                    .zip(parts)
                                    .zip(colors)
                            {
                                ui.small(
                                    RichText::new(format!("{label} {}", language.count(amount)))
                                        .color(color),
                                );
                            }
                        });
                    }
                });
                ui.add_space(10.0);
                if self.home_settings.show_live_rate() {
                    self.live_rate_ui(ui);
                } else {
                    data_card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.small(
                            RichText::new("LIVE VELOCITY")
                                .color(palette.secondary)
                                .monospace(),
                        );
                        ui.add_space(5.0);
                        ui.label("Enable the live token rate under Main in Settings.");
                        ui.add_space(22.0);
                    });
                }
                ui.add_space(8.0);
                data_card(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.small(RichText::new("TODAY'S WORKSPACES").strong().monospace());
                    ui.add_space(12.0);
                    let mut destination = None;
                    let mut draw = |ui: &mut Ui, index| {
                        data_card(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            match index {
                                0 => {
                                    ui.small("Device");
                                    ui.strong("This device");
                                    if let Some(tokens) = device_tokens {
                                        ui.small(format!(
                                            "{} {}",
                                            language.count(tokens),
                                            language.text(Text::Tokens)
                                        ));
                                    }
                                }
                                1 => {
                                    ui.small("Projects");
                                    let name = project
                                        .as_ref()
                                        .map_or("Browse projects", |(name, _)| name);
                                    if ui
                                        .add(
                                            egui::Button::new(name)
                                                .wrap_mode(egui::TextWrapMode::Truncate),
                                        )
                                        .clicked()
                                    {
                                        destination = Some(Page::Dashboard);
                                    }
                                    if let Some((_, count)) = &project {
                                        ui.small(if *count == 1 {
                                            "1 project".into()
                                        } else {
                                            format!("{count} projects")
                                        });
                                    }
                                }
                                _ => {
                                    ui.small("Sessions");
                                    let label = match sessions {
                                        Some(1) => "1 session".into(),
                                        Some(count) => format!("{count} sessions"),
                                        None => "Browse sessions".into(),
                                    };
                                    if ui.button(label).clicked() {
                                        destination = Some(Page::Sessions);
                                    }
                                }
                            }
                        });
                    };
                    if ui.available_width() >= 510.0 {
                        ui.columns(3, |columns| {
                            for (index, column) in columns.iter_mut().enumerate() {
                                draw(column, index);
                            }
                        });
                    } else {
                        for index in 0..3 {
                            draw(ui, index);
                        }
                    }
                    if let Some(page) = destination {
                        if page == Page::Dashboard {
                            self.dashboard_tab = DashboardTab::Projects;
                            self.project_view.range = ProjectRange::Today;
                            self.sync_detail_visibility(ui.ctx());
                        } else {
                            self.hub_receiver.local_sessions();
                            self.set_page(page, ui.ctx());
                        }
                    }
                });
            });
    }
}
