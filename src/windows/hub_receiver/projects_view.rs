use crate::desktop_locale::{phrase, tokens_label};
use crate::hub::projects::ProjectReport;
use crate::hub_client::{Connection, ProjectRange, ProjectReply, ProjectRequest, State, Status};
use eframe::egui::{CollapsingHeader, ComboBox, Ui};

use super::super::{BenchmarkEvent, emit_benchmark};

#[derive(Default)]
pub(super) struct ProjectsView {
    range: ProjectRange,
    selected: bool,
    requested: Option<ProjectRequest>,
    reply: Option<ProjectReply>,
}

impl ProjectsView {
    pub(super) fn ui(&mut self, ui: &mut Ui) {
        CollapsingHeader::new(phrase(ui, "Hub projects")).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ComboBox::from_label(phrase(ui, "Project date range"))
                    .selected_text(phrase(ui, self.range.label()))
                    .show_ui(ui, |ui| {
                        for range in [
                            ProjectRange::Today,
                            ProjectRange::Month,
                            ProjectRange::AllTime,
                        ] {
                            ui.selectable_value(&mut self.range, range, phrase(ui, range.label()));
                        }
                    });
                if ui.button(phrase(ui, "Show Hub projects")).clicked() {
                    self.select(self.range);
                    ui.ctx().request_repaint();
                }
            });
            if !self.selected {
                return;
            }
            let Some((_, result)) = self
                .reply
                .as_ref()
                .filter(|(request, _)| request.1 == self.range)
            else {
                ui.label(phrase(ui, "Reading Hub projects…"));
                return;
            };
            match result {
                Ok(report) => show(ui, report),
                Err(message) => {
                    ui.label(phrase(ui, message));
                }
            }
        });
    }

    pub(super) fn select(&mut self, range: ProjectRange) {
        self.range = range;
        self.selected = true;
        self.requested = None;
        self.reply = None;
    }

    pub(super) fn poll(&mut self, connection: &Connection, state: &State, benchmark: bool) {
        let request = state
            .snapshot
            .as_ref()
            .filter(|_| self.selected && state.status == Status::Connected)
            .map(|snapshot| ProjectRequest(snapshot.project_revision, self.range));
        while let Some((received, report)) = connection.project_reply() {
            if request == Some(received) {
                if benchmark {
                    emit_benchmark(BenchmarkEvent::HubProjects {
                        range: received.1,
                        result: report.as_ref().ok().map(|report| serde_json::json!(report)),
                    });
                }
                self.reply = Some((received, report));
            }
        }
        let Some(request) = request else {
            self.requested = None;
            self.reply = None;
            return;
        };
        if self
            .reply
            .as_ref()
            .is_some_and(|(received, _)| *received != request)
        {
            self.reply = None;
        }
        if self.requested != Some(request) && connection.fetch_projects(request) {
            self.requested = Some(request);
        }
    }
}

fn show(ui: &mut Ui, report: &ProjectReport) {
    if report.rows.is_empty() {
        ui.label(phrase(ui, "No shared projects for this range."));
    } else {
        let mut rows: Vec<_> = report.rows.values().collect();
        rows.sort_by(|left, right| {
            right
                .tokens
                .cmp(&left.tokens)
                .then_with(|| left.label.cmp(&right.label))
        });
        eframe::egui::ScrollArea::vertical()
            .id_salt("remote-hub-projects")
            .max_height(280.0)
            .show_rows(ui, 22.0, rows.len(), |ui, range| {
                for project in &rows[range] {
                    ui.horizontal(|ui| {
                        ui.strong(&project.label);
                        let tokens = tokens_label(ui, project.tokens);
                        ui.label(format!("{tokens} · ${:.4}", project.cost_usd));
                    });
                }
            });
    }
    if report.incomplete {
        ui.label(phrase(
            ui,
            "Some devices have not shared a complete project report.",
        ));
    }
}
