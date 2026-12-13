use crate::hub_client::{Connection, Endpoint, State, Status};
use eframe::egui::{Context, TextEdit, Ui};

use super::{BenchmarkEvent, emit_benchmark, format_tokens};

#[derive(Default)]
pub(super) struct Receiver {
    address: String,
    secret: String,
    error: Option<&'static str>,
    connection: Option<Connection>,
    state: State,
    reported: State,
}

impl Receiver {
    pub(super) fn summary(&self, hosting: bool) -> &'static str {
        match (hosting, self.state.status) {
            (true, Status::Connected) => "Hosting and connected",
            (true, Status::Connecting | Status::Reconnecting) => "Hosting and connecting",
            (true, _) => "Hub running",
            (false, Status::Connected) => "Connected to Hub",
            (false, Status::Connecting | Status::Reconnecting) => "Connecting to Hub",
            (false, Status::Unauthorized | Status::Rejected) => "Connection needs attention",
            (false, Status::Disconnected) => "Local only",
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        ui.heading("Connect to a Hub");
        ui.add_enabled_ui(self.connection.is_none(), |ui| {
            let address = ui.label("Hub address");
            if ui
                .add(TextEdit::singleline(&mut self.address).char_limit(2048))
                .labelled_by(address.id)
                .changed()
            {
                self.secret.clear();
            }
            let secret = ui.label("Hub secret");
            let mut field = TextEdit::singleline(&mut self.secret)
                .id_salt("desktop-hub-secret")
                .password(true)
                .char_limit(512)
                .show(ui);
            field.state.clear_undoer();
            field.state.store(ui.ctx(), field.response.id);
            field.response.response.labelled_by(secret.id);
            if ui.button("Connect").clicked() {
                self.connect(ui.ctx());
            }
        });
        if self.connection.is_some() && ui.button("Disconnect").clicked() {
            self.disconnect();
        }
        ui.label(match self.state.status {
            Status::Disconnected => "Disconnected",
            Status::Connecting => "Connecting to Hub…",
            Status::Connected => "Connected to Hub",
            Status::Reconnecting => "Reconnecting to Hub…",
            Status::Unauthorized => "Hub rejected the secret. Check it and connect again.",
            Status::Rejected => "Could not open a stats stream at this Hub address.",
        });
        if let Some(error) = self.error {
            ui.label(error);
        }
        if let Some(snapshot) = self.state.snapshot {
            let label = if self.state.status == Status::Reconnecting {
                "Last received Today usage"
            } else {
                "Remote Today usage"
            };
            let total = snapshot.today.map_or_else(
                || "Unavailable".to_owned(),
                |total| format!("{} tokens", format_tokens(total)),
            );
            ui.label(format!("{label} · {total}"));
            ui.label(format!("Devices · {}", format_tokens(snapshot.devices)));
        }
    }

    pub(super) fn poll(&mut self, benchmark: bool) {
        if let Some(connection) = &mut self.connection {
            self.state = connection.state();
            if self.state.status.finished() {
                self.connection = None;
            }
        }
        if benchmark && self.state != self.reported {
            self.reported = self.state;
            emit_benchmark(BenchmarkEvent::HubClient {
                status: self.state.status.code(),
                today: self.state.snapshot.and_then(|snapshot| snapshot.today),
                devices: self.state.snapshot.map(|snapshot| snapshot.devices),
            });
        }
    }

    pub(super) fn benchmark(&mut self, address: String, secret: String, ctx: &Context) {
        self.disconnect();
        self.address = address;
        self.secret = secret;
        self.connect(ctx);
    }

    pub(super) fn disconnect(&mut self) {
        self.connection = None;
        self.secret.clear();
        self.state = State::default();
        self.error = None;
    }

    fn connect(&mut self, ctx: &Context) {
        let endpoint = match Endpoint::new(&self.address, &self.secret) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        self.secret.clear();
        let ctx = ctx.clone();
        match Connection::start(endpoint, move || ctx.request_repaint()) {
            Ok(mut connection) => {
                self.state = connection.state();
                self.connection = Some(connection);
                self.error = None;
            }
            Err(_) => self.error = Some("Could not start the Hub connection."),
        }
    }
}
