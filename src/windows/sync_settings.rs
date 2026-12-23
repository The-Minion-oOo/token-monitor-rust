//! Settings → Multi-device Sync.

use super::hub_receiver::{Devices, online};
use super::model_settings::Change;
use super::{TrayApp, hub_receiver};
use crate::desktop_look::rows::{card, note};
use crate::hub::Hub;
use eframe::egui::{Button, ComboBox, Context, Ui};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Method {
    Local,
    Client,
    Host,
}

impl Method {
    const ALL: [Self; 3] = [Self::Local, Self::Client, Self::Host];

    /// Hosting comes first for a profile that also has a connection.
    fn of(hosting: bool, client: bool) -> Self {
        match (hosting, client) {
            (true, _) => Self::Host,
            (false, true) => Self::Client,
            (false, false) => Self::Local,
        }
    }

    fn text(self) -> [&'static str; 2] {
        match self {
            Self::Local => ["Local only", "This device only."],
            Self::Client => [
                "Connect to a hub",
                "Send this device's usage to a hub elsewhere.",
            ],
            Self::Host => [
                "Host hub on this device",
                "Open a hub here so other devices can connect.",
            ],
        }
    }
}

fn method_ui(ui: &mut Ui, method: Method, can_host: bool) -> Option<Method> {
    let mut chosen = None;
    let label = ui.label("Sync method");
    ComboBox::from_id_salt("sync-method")
        .selected_text(method.text()[0])
        .show_ui(ui, |ui| {
            for option in Method::ALL {
                let [name, detail] = option.text();
                let row = Button::selectable(option == method, name);
                let row = ui.add_enabled(can_host || option != Method::Host, row);
                // Choosing the current method again changes nothing.
                if row.on_hover_text(detail).clicked() && option != method {
                    chosen = Some(option);
                }
            }
            ui.add_enabled(false, Button::selectable(false, "iCloud Drive"))
                .on_disabled_hover_text("iCloud Drive sync is available on macOS only");
        })
        .response
        .labelled_by(label.id);
    note(ui, method.text()[1]);
    if method == Method::Local {
        ui.strong("No Hub yet");
        note(
            ui,
            "Connect to or host a Hub to combine usage from your other devices.",
        );
    }
    chosen
}

fn summary(method: Method, hosted: Option<&Hub>, receiver: &hub_receiver::Receiver) -> String {
    let online = match hosted {
        Some(hub) if method != Method::Client => online(&hub.devices()),
        _ => online(receiver.devices()),
    };
    let name = method.text()[0];
    if online.is_empty() {
        name.to_owned()
    } else {
        format!("{name} · {online}")
    }
}

impl TrayApp {
    fn sync_method(&self) -> Method {
        let hosting = self
            .android_sync
            .as_ref()
            .is_some_and(|sync| sync.enabled());
        Method::of(hosting, self.hub_receiver.is_client())
    }

    pub(super) fn sync_summary(&self) -> String {
        summary(self.sync_method(), self.hub.as_ref(), &self.hub_receiver)
    }

    /// Only one method runs at a time. Switching keeps saved Hubs and secrets.
    fn set_sync_method(&mut self, method: Method, ctx: &Context) {
        if let Some(sync) = &mut self.android_sync
            && method != Method::Host
        {
            sync.turn_off(&mut self.hub);
        }
        self.hub_receiver.set_client(method == Method::Client, ctx);
        if let Some(sync) = &mut self.android_sync
            && method == Method::Host
            && self.hub.is_none()
        {
            sync.host(&mut self.hub);
            self.publish_hub();
        }
    }

    pub(super) fn benchmark_sync(&mut self, method: Method, port: Option<u16>, ctx: &Context) {
        if let (Some(sync), Some(port)) = (&mut self.android_sync, port) {
            sync.benchmark_host(port, &mut self.hub);
        }
        self.set_sync_method(method, ctx);
        self.publish_hub();
    }

    pub(super) fn sync_ui(&mut self, ui: &mut Ui) {
        let method = self.sync_method();
        let mut chosen = None;
        card(ui, "", |ui| {
            chosen = method_ui(ui, method, self.android_sync.is_some());
            if method == Method::Local {
                self.hub_receiver.error_ui(ui);
                if let Some(sync) = &self.android_sync {
                    sync.message_ui(ui);
                }
            }
        });
        if let Some(method) = chosen {
            self.set_sync_method(method, ui.ctx());
            ui.ctx().request_repaint();
            return;
        }

        let client = self.hub_receiver.is_client();
        if client {
            self.hub_receiver.connection_ui(ui);
        }
        if let Some(sync) = &mut self.android_sync {
            if method == Method::Host && sync.ui(ui, &mut self.hub) {
                self.publish_hub();
            }
        } else if let Some(hub) = &self.hub {
            card(ui, "", |ui| {
                ui.label("This Hub was started from the command line.");
                ui.monospace(format!("http://{}", hub.address));
            });
        }
        if let Some(hub) = &self.hub {
            ui.push_id("hosted-hub", |ui| {
                self.hub_receiver.devices_ui(ui, Devices::Hosted(hub));
            });
        }
        if client {
            ui.push_id("connected-hub", |ui| {
                self.hub_receiver.devices_ui(ui, Devices::Connected);
            });
            self.hub_receiver.this_device_ui(ui);
        }
        let mut host = self
            .android_sync
            .as_mut()
            .filter(|_| method == Method::Host);
        let accepts = host.as_ref().map(|sync| sync.accepts_titles());
        let change = self
            .hub_receiver
            .additional_ui(ui, &mut self.model_settings, accepts, |ui| {
                if let Some(sync) = &mut host {
                    sync.titles_ui(ui, self.hub.as_ref());
                }
            });
        if client {
            self.hub_receiver.remote_usage_ui(ui);
        }
        match change {
            Change::None => {}
            Change::Alias => self.session_view.filtered_day = None,
            Change::Price => self.refresh_model_costs(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::drawn;

    #[test]
    fn choosing_the_current_method_again_does_nothing() {
        use eframe::egui::accesskit::{Action, ActionRequest, TreeId};
        use eframe::egui::{Event, RawInput};

        let choose = |current: Method, name: &str| {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut chosen = None;
            let mut frame = |events| {
                let input = RawInput {
                    events,
                    ..RawInput::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    chosen = chosen.or(method_ui(ui, current, true));
                });
                output.textures_delta.clear();
                output.platform_output.accesskit_update.unwrap()
            };
            let mut tree = frame(Vec::new());
            // The first click opens the menu, whose value is the current method.
            for by_value in [true, false] {
                let (target, _) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        if by_value {
                            node.value() == Some(current.text()[0])
                        } else {
                            node.label() == Some(name)
                        }
                    })
                    .unwrap();
                frame(vec![Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Click,
                    target_tree: TreeId::ROOT,
                    target_node: *target,
                    data: None,
                })]);
                tree = frame(Vec::new());
            }
            chosen
        };
        for method in Method::ALL {
            assert_eq!(choose(method, method.text()[0]), None);
        }
        let host = Method::Host.text()[0];
        assert_eq!(choose(Method::Local, host), Some(Method::Host));
    }

    #[test]
    fn local_only_is_the_default_and_names_each_method() {
        assert_eq!(Method::of(false, false), Method::Local);
        assert_eq!(Method::of(false, true), Method::Client);
        assert_eq!(Method::of(true, true), Method::Host);

        let labels = drawn(|ui| {
            method_ui(ui, Method::Local, true);
        });
        for label in ["Sync method", "This device only.", "No Hub yet"] {
            assert!(labels.contains_key(label), "{label}: {labels:?}");
        }
        let labels = drawn(|ui| {
            method_ui(ui, Method::Host, true);
        });
        assert!(labels.contains_key("Open a hub here so other devices can connect."));
        assert!(!labels.contains_key("No Hub yet"));

        let root = tempfile::tempdir().unwrap();
        let receiver = hub_receiver::Receiver::open(root.path(), &Context::default());
        assert_eq!(summary(Method::Local, None, &receiver), "Local only");
    }
}
