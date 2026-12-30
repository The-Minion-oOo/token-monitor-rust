use super::super::{BenchmarkEvent, emit_benchmark, session_settings};
use crate::desktop_locale::{Text, fill, language, phrase, text, tokens_label};
use crate::desktop_look::marks::{self, Mark};
use crate::hub_client::{Connection, NamedRange, SessionReport, SessionRequest, State, Status};
use crate::usage::Tool;
use eframe::egui::{ComboBox, ScrollArea, Ui};
use std::fmt::Display;

#[derive(Clone, Default, PartialEq)]
enum Source {
    #[default]
    Local,
    Hub(Option<String>),
}

#[derive(Default)]
pub(super) struct SessionsView {
    source: Source,
    range: NamedRange,
    titles: Option<u64>,
    epoch: Option<u64>,
    serial: u64,
    request: Option<SessionRequest>,
    report: Option<Result<SessionReport, &'static str>>,
    reported: Option<SessionNotice>,
}

#[derive(Clone, PartialEq)]
struct SessionNotice {
    range: NamedRange,
    status: &'static str,
    count: Option<usize>,
    total: Option<u64>,
    titles: Option<usize>,
    dates: Option<[String; 2]>,
}

impl SessionsView {
    pub(super) fn remote(&self) -> bool {
        self.source != Source::Local
    }

    pub(super) fn new_connection(&mut self) {
        if self.remote() {
            self.source = Source::Hub(None);
        }
        self.epoch = None;
        self.request = None;
        self.report = None;
        self.titles = None;
    }

    pub(super) fn select(&mut self, device: Option<String>, range: NamedRange, titles: bool) {
        let same_selection = self.source == Source::Hub(device.clone()) && self.range == range;
        self.titles = if titles && same_selection {
            self.current_title_generation()
        } else {
            None
        };
        self.source = device.map_or(Source::Local, |id| Source::Hub(Some(id)));
        self.range = range;
        self.refresh();
    }

    fn current_title_generation(&self) -> Option<u64> {
        self.report.as_ref()?.as_ref().ok()?.title_generation
    }

    /// Whether the last read worked, once it has ended. Without a request there is nothing
    /// to wait for.
    pub(super) fn outcome(&self) -> Option<bool> {
        match (&self.request, &self.report) {
            (_, Some(report)) => Some(report.is_ok()),
            (None, None) => Some(false),
            (Some(_), None) => None,
        }
    }

    pub(super) fn refresh(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.report = None;
    }

    pub(super) fn select_ui(&mut self, ui: &mut Ui, state: &State) {
        let devices = state
            .snapshot
            .as_ref()
            .filter(|_| state.status == Status::Connected)
            .map(|snapshot| snapshot.devices.as_ref())
            .unwrap_or_default();
        if devices.is_empty() && !self.remote() {
            return;
        }
        let previous = self.source.clone();
        let label = match &self.source {
            Source::Local => phrase(ui, "This computer"),
            Source::Hub(None) => phrase(ui, "Choose a device"),
            Source::Hub(Some(id)) => devices.iter().find(|device| device.id == *id).map_or_else(
                || phrase(ui, "Hub device unavailable"),
                |device| device.name.as_str(),
            ),
        };
        ComboBox::from_label(phrase(ui, "Session source"))
            .selected_text(label)
            .show_ui(ui, |ui| {
                let here = phrase(ui, "This computer");
                ui.selectable_value(&mut self.source, Source::Local, here);
                for device in devices {
                    ui.selectable_value(
                        &mut self.source,
                        Source::Hub(Some(device.id.clone())),
                        &device.name,
                    );
                }
            });
        if self.source != previous {
            self.titles = None;
            self.refresh();
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, state: &State) {
        let before = (self.range, self.titles);
        let generation = self.current_title_generation();
        ui.horizontal_wrapped(|ui| {
            ComboBox::from_label(phrase(ui, "Session date range"))
                .selected_text(text(ui, name(self.range)))
                .show_ui(ui, |ui| {
                    for range in NamedRange::ALL {
                        let name = text(ui, name(range));
                        ui.selectable_value(&mut self.range, range, name);
                    }
                });
            let hidden = session_settings::titles_hidden(ui);
            if hidden {
                self.titles = None;
            }
            let mut show_titles = self.titles.is_some();
            let show = phrase(ui, "Show shared titles");
            if ui
                .add_enabled(
                    !hidden && (generation.is_some() || show_titles),
                    eframe::egui::Checkbox::new(&mut show_titles, show),
                )
                .changed()
            {
                self.titles = show_titles.then_some(generation).flatten();
            }
        });
        if before != (self.range, self.titles) {
            self.refresh();
        }

        if state.status != Status::Connected {
            ui.label(phrase(ui, "Connect to the Hub to view shared sessions."));
        } else if let Some(report) = self.report.as_ref() {
            match report {
                Ok(report) => show(ui, report),
                Err(error) => {
                    ui.label(phrase(ui, error));
                }
            }
        } else if self.request.is_some() {
            ui.label(phrase(ui, "Reading shared sessions…"));
        } else {
            let none = "No shared sessions are available for this selection.";
            ui.label(phrase(ui, none));
        }
    }

    pub(super) fn poll(
        &mut self,
        connection: Option<&Connection>,
        state: &State,
        active: bool,
        benchmark: bool,
    ) {
        let snapshot = state
            .snapshot
            .as_ref()
            .filter(|_| state.status == Status::Connected && active);
        let epoch = snapshot.map(|snapshot| snapshot.connection_epoch);
        if self.epoch != epoch {
            self.epoch = epoch;
            self.titles = None;
            self.refresh();
        }
        if self.titles.is_some()
            && let (Some(snapshot), Source::Hub(Some(id))) = (snapshot, &self.source)
            && !snapshot.devices.iter().any(|device| device.id == *id)
        {
            self.titles = None;
            self.refresh();
        }
        let mut request = match (snapshot, &self.source) {
            (Some(snapshot), Source::Hub(Some(id))) => {
                snapshot.session_request(id, self.range, self.titles, self.serial)
            }
            _ => None,
        };
        if self.request != request {
            self.serial = self.serial.wrapping_add(1);
            if let Some(request) = &mut request {
                request.nonce = self.serial;
            }
            self.report = None;
            self.request = request.clone();
            if let Some(connection) = connection {
                connection.request_sessions(request);
            }
        }
        if let Some(connection) = connection {
            while let Some((request, report)) = connection.session_reply() {
                if self.request.as_ref() == Some(&request) {
                    if let Ok(report) = &report
                        && self.titles.is_some()
                        && self.titles != report.title_generation
                    {
                        self.titles = None;
                        if let Some(request) = &mut self.request {
                            request.titles = None;
                        }
                    }
                    self.report = Some(report);
                }
            }
        }
        if benchmark && active && self.remote() {
            let report = self.report.as_ref().and_then(|report| report.as_ref().ok());
            let status = match (&self.request, &self.report) {
                (_, Some(Ok(_))) => "ready",
                (_, Some(Err(_))) => "error",
                (Some(_), None) => "loading",
                (None, None) => "unavailable",
            };
            let notice = SessionNotice {
                range: self.range,
                status,
                count: report.map(|report| report.rows.len()),
                total: report.map(|report| report.total),
                titles: report
                    .map(|report| report.rows.iter().filter(|row| row.title.is_some()).count()),
                dates: report.map(|report| [report.start.clone(), report.end.clone()]),
            };
            if self.reported.as_ref() != Some(&notice) {
                emit_benchmark(BenchmarkEvent::HubSessions {
                    range: notice.range,
                    status: notice.status,
                    count: notice.count,
                    total: notice.total,
                    titles: notice.titles,
                    dates: notice.dates.clone(),
                });
                self.reported = Some(notice);
            }
        } else {
            self.reported = None;
        }
    }
}

fn name(range: NamedRange) -> Text {
    match range {
        NamedRange::Yesterday => Text::Yesterday,
        NamedRange::Week => Text::ThisWeek,
        NamedRange::Last7 => Text::Last7Days,
        NamedRange::Last30 => Text::Last30Days,
    }
}

fn show(ui: &mut Ui, report: &SessionReport) {
    ui.heading(tokens_label(ui, language(ui).count(report.total)));
    let dates: [(&str, &dyn Display); 2] = [("first", &report.start), ("last", &report.end)];
    ui.small(fill(ui, "{first} through {last}", &dates));
    if report.rows.is_empty() {
        ui.label(phrase(ui, "No shared sessions in this range."));
        return;
    }
    let line = ui.text_style_height(&eframe::egui::TextStyle::Body);
    let row_height = 2.0 * line + 8.0;
    ScrollArea::vertical()
        .id_salt("remote-session-results")
        .auto_shrink([false, false])
        .show_rows(ui, row_height, report.rows.len(), |ui, positions| {
            for row in &report.rows[positions] {
                ui.vertical(|ui| {
                    // Every row is as high as the scroll area expects.
                    ui.set_min_height(row_height);
                    ui.spacing_mut().interact_size.y = line;
                    ui.horizontal(|ui| {
                        if let Some(tool) = Tool::ALL.into_iter().find(|tool| tool.id() == row.tool)
                        {
                            marks::mark(ui, Mark::Tool(tool), 10.0);
                        }
                        ui.strong(row.title.as_deref().unwrap_or(&row.tool));
                    });
                    ui.horizontal(|ui| {
                        if let Some(model) = &row.model {
                            ui.small(model);
                        }
                        ui.small(tokens_label(ui, language(ui).count(row.tokens)));
                    });
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::fixed_ranges::read::SessionRow;
    use eframe::egui::{self, epaint::Shape};

    #[test]
    fn shared_sessions_show_the_logo_of_their_tool() {
        let row = |tool: &str| SessionRow {
            tool: tool.into(),
            model: Some("model-a".into()),
            title: Some(format!("Paint gate {tool}")),
            last_used: None,
            tokens: 70,
        };
        let report = SessionReport {
            start: "2026-12-01".into(),
            end: "2026-12-02".into(),
            total: 210,
            rows: ["codex", "claude", "from-a-later-version"].map(row).into(),
            title_generation: None,
        };
        let ctx = egui::Context::default();
        let mut step = 0.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let line = ui.text_style_height(&egui::TextStyle::Body);
            step = 2.0 * line + 8.0 + ui.spacing().item_spacing.y;
            show(ui, &report);
        });
        output.textures_delta.clear();
        let mut logos = Vec::new();
        let mut names = Vec::new();
        for draw in &output.shapes {
            match &draw.shape {
                Shape::Text(text) if text.galley.text().starts_with("Paint") => {
                    names.push(text.visual_bounding_rect().center().y);
                }
                shape if shape.texture_id() != egui::TextureId::default() => {
                    logos.push(shape.visual_bounding_rect().center().y);
                }
                _ => {}
            }
        }
        assert_eq!((names.len(), logos.len()), (3, 2));
        assert!((names[2] - names[0] - 2.0 * step).abs() < 1.5, "{names:?}");
        for (name, logo) in names.iter().zip(logos) {
            assert!((name - logo).abs() < 2.0, "{name} {logo}");
        }
    }

    #[test]
    fn every_state_is_translated() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let language = crate::desktop_locale::Language::Spanish;
        crate::desktop_locale::Settings::open(profile.path(), &ctx, true).choose(language, &ctx);
        let texts = |view: &mut SessionsView, state: &State| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                view.select_ui(ui, state);
                view.ui(ui, state);
            });
            output.textures_delta.clear();
            let texts = output.shapes.iter().filter_map(|draw| match &draw.shape {
                Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            });
            texts.collect::<Vec<_>>()
        };
        let report = |rows: Vec<SessionRow>| SessionReport {
            start: "2026-12-01".into(),
            end: "2026-12-02".into(),
            total: 210,
            rows,
            title_generation: None,
        };
        let row = SessionRow {
            tool: "codex".into(),
            model: None,
            title: None,
            last_used: None,
            tokens: 70,
        };
        let connected = State {
            status: Status::Connected,
            ..State::default()
        };
        let away = "Conéctate al Hub para ver las sesiones compartidas.";
        let none = "No hay sesiones compartidas para esta selección.";
        let late = "La solicitud de sesiones al Hub agotó el tiempo de espera.";
        for (state, reply, wanted) in [
            (&State::default(), None, vec![away]),
            (&connected, None, vec![none]),
            (
                &connected,
                Some(Err("The Hub session request timed out.")),
                vec![late],
            ),
            (
                &connected,
                Some(Ok(report(Vec::new()))),
                vec![
                    "Del 2026-12-01 al 2026-12-02",
                    "No hay sesiones compartidas en este periodo.",
                ],
            ),
            (
                &connected,
                Some(Ok(report(vec![row]))),
                vec!["210 tokens", "70 tokens"],
            ),
        ] {
            let mut view = SessionsView {
                source: Source::Hub(None),
                report: reply,
                ..SessionsView::default()
            };
            let shown = texts(&mut view, state);
            let controls = [
                "Elige un dispositivo",
                "Origen de las sesiones",
                "Periodo de las sesiones",
                "Mostrar títulos compartidos",
            ];
            for text in controls.into_iter().chain(wanted) {
                assert!(shown.iter().any(|shown| shown == text), "{text}: {shown:?}");
            }
        }
    }

    #[test]
    fn a_refresh_ends_when_there_is_nothing_to_ask_the_hub() {
        let mut view = SessionsView::default();
        view.select(Some("studio".into()), NamedRange::default(), false);
        view.poll(None, &State::default(), true, false);
        view.refresh();
        assert_eq!(view.outcome(), Some(false));
    }
}
