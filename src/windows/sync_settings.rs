//! Settings → Multi-device Sync.

use super::android_sync::AndroidSync;
use super::hub_receiver::{Devices, online, this_icon};
use super::model_settings::Change;
use super::{TrayApp, hub_receiver};
use crate::calendar;
use crate::desktop_locale::{Language, phrase, week_start};
use crate::desktop_look::{
    icons,
    rows::{heading, node, note, rule, value, wide_frame, wide_menu},
};
use crate::hub::Hub;
use eframe::egui::{Button, Context, Ui};
use std::mem;

const AGENT_SENDS: &str = "An agent on this computer already sends its usage to a Hub, so the app doesn’t send it as well. Stop the agent to send it from here.";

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

impl Method {
    fn icon(self) -> icons::Icon {
        match self {
            Self::Local => icons::DEVICE,
            Self::Client => icons::LINK,
            Self::Host => icons::HOST,
        }
    }
}

fn method_ui(ui: &mut Ui, method: Method, can_host: bool) -> Option<Method> {
    let mut chosen = None;
    let [name, _] = method.text();
    wide_menu(ui, "Sync method", Some(method.icon()), name, |ui| {
        for option in Method::ALL {
            let [name, detail] = option.text();
            let row = Button::selectable(option == method, phrase(ui, name));
            let row = ui.add_enabled(can_host || option != Method::Host, row);
            // Choosing the current method again changes nothing.
            if row.clicked() && option != method {
                chosen = Some(option);
            }
            note(ui, detail);
        }
        // On a Mac this has a card of its own, beside any of the methods.
        if cfg!(not(target_os = "macos")) {
            ui.add_enabled(false, Button::selectable(false, "iCloud Drive"));
            note(ui, "iCloud Drive sync is available on macOS only");
        }
    });
    rule(ui);
    if method == Method::Local {
        node(ui, icons::LINK, None, |ui| {
            ui.label(heading(ui, phrase(ui, "No Hub yet")));
            note(
                ui,
                "Connect to or host a Hub to combine usage from your other devices.",
            );
        });
        ui.add_space(4.0);
    }
    chosen
}

fn summary(
    method: Method,
    hosted: Option<&Hub>,
    receiver: &hub_receiver::Receiver,
    language: Language,
) -> String {
    let online = match hosted {
        Some(hub) if method != Method::Client => online(&hub.devices(), language),
        _ => online(receiver.devices(), language),
    };
    let name = language.phrase(method.text()[0]);
    if online.is_empty() {
        name.to_owned()
    } else {
        format!("{name} · {online}")
    }
}

fn method(sync: Option<&AndroidSync>, receiver: &hub_receiver::Receiver) -> Method {
    let hosting = sync.is_some_and(AndroidSync::enabled);
    Method::of(hosting, receiver.is_client())
}

/// Whether this device shares usage with others in either direction.
pub(super) fn synced(
    sync: Option<&AndroidSync>,
    hub: Option<&Hub>,
    receiver: &hub_receiver::Receiver,
) -> bool {
    hub.is_some() || method(sync, receiver) != Method::Local
}

impl TrayApp {
    fn sync_method(&self) -> Method {
        method(self.android_sync.as_ref(), &self.hub_receiver)
    }

    /// Collects This Week again when a new sync method starts it on another day.
    pub(super) fn follow_week_start(&mut self, ctx: &Context) {
        let sync = self.android_sync.as_ref();
        let synced = synced(sync, self.hub.as_ref(), &self.hub_receiver);
        if mem::replace(&mut self.synced, synced) != synced
            && calendar::set_week_start(week_start(synced))
        {
            self.restart_collection(ctx, false);
        }
    }

    pub(super) fn sync_summary(&self, language: Language) -> String {
        summary(
            self.sync_method(),
            self.hub.as_ref(),
            &self.hub_receiver,
            language,
        )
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
            sync.benchmark_networks();
            sync.benchmark_host(port, &mut self.hub);
        }
        self.set_sync_method(method, ctx);
        self.publish_hub();
    }

    pub(super) fn sync_ui(&mut self, ui: &mut Ui) {
        let method = self.sync_method();
        let client = self.hub_receiver.is_client();
        let mut chosen = None;
        let mut started = false;
        let mut renamed = false;
        let computer = self.hub_receiver.computer().to_owned();
        wide_frame(ui, |ui| {
            chosen = method_ui(ui, method, self.android_sync.is_some());
            if chosen.is_some() {
                return;
            }
            if self.usage_senders.iter().any(|sender| sender.elsewhere()) {
                note(ui, phrase(ui, AGENT_SENDS));
            }
            if method == Method::Local {
                self.hub_receiver.error_ui(ui);
                if let Some(sync) = &self.android_sync {
                    sync.message_ui(ui);
                }
            }
            let rail = client
                .then(|| self.hub_receiver.connection_ui(ui))
                .flatten();
            if let Some(sync) = &mut self.android_sync {
                if method == Method::Host {
                    if client {
                        rule(ui);
                    }
                    started = sync.ui(ui, &mut self.hub);
                }
            } else if let Some(hub) = &self.hub {
                rule(ui);
                ui.label(phrase(ui, "This Hub was started from the command line."));
                let address = format!("http://{}", hub.address);
                value(ui, &address, ui.available_width());
            }
            // It stands with the connection, which stays closed once it works.
            if !client || method == Method::Host || self.hub_receiver.changes_connection() {
                renamed = self.hub_receiver.device_id_ui(ui, self.hub.as_ref());
            }
            if let Some(hub) = &self.hub {
                ui.push_id("hosted-hub", |ui| {
                    self.hub_receiver.devices_ui(ui, Devices::Hosted(hub), None);
                });
            }
            if client {
                ui.push_id("connected-hub", |ui| {
                    self.hub_receiver.devices_ui(ui, Devices::Connected, rail);
                });
            }
        });
        #[cfg(target_os = "macos")]
        self.companions.icloud_ui(ui);
        if let Some(method) = chosen {
            self.set_sync_method(method, ui.ctx());
            ui.ctx().request_repaint();
            return;
        }
        if renamed {
            if let Some(hub) = &self.hub {
                hub.remove_device(&computer);
            }
            self.own_hub.leave();
            self.dashboard_window.computer = self.hub_receiver.computer().into();
        }
        if started || renamed {
            self.publish_hub();
        }
        let (hub, device) = self.monitor_hub();
        let target = hub.map(|hub| super::system_monitor::target(&hub, &device));
        let mut host = self
            .android_sync
            .as_mut()
            .filter(|_| method == Method::Host);
        let previous_lifetime = host
            .as_ref()
            .is_some_and(|sync| sync.choices().lifetime_history);
        let host_switches = host.as_ref().map(|sync| {
            let own = sync.choices();
            [
                sync.accepts_titles(),
                own.spend,
                own.lifetime_history,
                own.sessions,
                own.details,
                own.projects,
                own.titles,
            ]
        });
        let host_switches = host_switches.as_ref().map(<[bool; 7]>::as_slice);
        let mut change = Change::None;
        let listed = self.hub.is_some() || (client && self.hub_receiver.lists_this_device());
        wide_frame(ui, |ui| {
            if !listed {
                this_icon(ui);
            }
            // The form has the switch itself, and saving it would overrule a second one.
            if client && !self.hub_receiver.changes_connection() {
                self.hub_receiver.this_device_ui(ui);
            }
            self.monitor_settings.share_ui(ui, target.as_deref());
            change = self.hub_receiver.additional_ui(
                ui,
                &mut self.model_settings,
                host_switches,
                |ui| {
                    if let Some(sync) = &mut host {
                        ui.push_id("own-hub", |ui| {
                            sync.titles_ui(ui, self.hub.as_ref());
                            sync.sessions_ui(ui);
                        });
                    }
                },
            );
        });
        let shares_lifetime = host
            .as_ref()
            .is_some_and(|sync| sync.choices().lifetime_history);
        if previous_lifetime != shares_lifetime {
            if !shares_lifetime && let Some(hub) = &self.hub {
                self.own_hub
                    .withdraw_lifetime_history(hub, self.hub_receiver.computer());
            }
            self.publish_hub();
        }
        self.apply_model_settings_change(change);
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
        for label in ["Sync method", "Local only", "No Hub yet"] {
            assert!(labels.contains_key(label), "{label}: {labels:?}");
        }
        let labels = drawn(|ui| {
            method_ui(ui, Method::Host, true);
        });
        assert!(labels.contains_key("Host hub on this device"));
        assert!(!labels.contains_key("No Hub yet"));

        let root = tempfile::tempdir().unwrap();
        let receiver = hub_receiver::Receiver::open(root.path(), &Context::default());
        assert_eq!(
            summary(Method::Local, None, &receiver, Language::English),
            "Local only"
        );
    }
}
