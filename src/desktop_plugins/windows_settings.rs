//! Settings → Plugins on Windows.

use super::{PageAction, Plugins, Preferences};
use crate::windows::settings_rows::{card, menu, note, switch_row};
use eframe::egui::{Align, Button, Key, Layout, TextEdit, Ui};

const NAME: &str = "Quota alerts";
const GUIDE: &str =
    "https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/PLUGIN_COMPATIBILITY.md";
const TYPES: [&str; 6] = [
    "All types",
    "Widgets",
    "Pages",
    "Appearance",
    "Automation",
    "Limits",
];
const AUTOMATION: usize = 4;

#[derive(Default)]
pub(super) struct View {
    detail: bool,
    kind: usize,
    /// The open Uninstall panel, and whether it keeps the preferences.
    uninstall: Option<bool>,
}

impl Plugins {
    /// The section summary. The badge says the plugin API may change.
    pub(crate) fn summary(&self) -> &'static str {
        match (self.installed(), self.saved.plugins_enabled, self.running()) {
            (false, ..) => "Experimental",
            (_, false, _) => "Experimental · off",
            (_, _, true) => "Experimental · 1 of 1 on",
            (_, _, false) => "Experimental · 0 of 1 on",
        }
    }

    pub(crate) fn windows_settings(&mut self, ui: &mut Ui) -> Option<PageAction> {
        if std::mem::take(&mut self.focus_settings) {
            self.view.detail = true;
        }
        let action = if self.view.detail && self.installed() {
            self.detail_ui(ui);
            None
        } else {
            self.view.detail = false;
            self.list_ui(ui)
        };
        self.settings_feedback(ui);
        self.settings_drawn = true;
        action
    }

    fn list_ui(&mut self, ui: &mut Ui) -> Option<PageAction> {
        let mut action = None;
        ui.strong("Customize Token Monitor to suit your needs.");
        note(
            ui,
            "The plugin API is experimental and may change. Token Monitor Rust runs its own version of each supported plugin, so code inside a package never runs.",
        );
        ui.hyperlink_to("User guide", GUIDE);
        ui.separator();
        let installed = self.installed();
        ui.strong(format!("Installed ({})", u8::from(installed)));
        ui.horizontal_wrapped(|ui| {
            let count = if installed { "1 plugin" } else { "0 plugins" };
            ui.label(if self.saved.plugins_enabled {
                count.to_owned()
            } else {
                format!("{count} · Paused")
            });
            let import = Button::new("Install from file");
            if ui.add_enabled(self.pending.is_none(), import).clicked() {
                action = Some(PageAction::Choose);
            }
            ui.menu_button("More plugin actions", |ui| {
                let mut enabled = self.saved.plugins_enabled;
                if switch_row(ui, "Enable plugins", &mut enabled) {
                    self.enable_all(enabled);
                }
                if ui.button("Reload").clicked() {
                    self.reload();
                    ui.close();
                }
            });
        });
        self.package_ui(ui);
        if !installed {
            if self.valid_settings {
                note(
                    ui,
                    "No plugins found. Choose Install from file to add a supported package.",
                );
            }
            return action;
        }
        if let Some(kind) = menu(ui, "Plugin type", TYPES[self.view.kind], TYPES.iter()) {
            self.view.kind = kind;
        }
        if ![0, AUTOMATION].contains(&self.view.kind) {
            note(ui, "No matching plugins.");
            return action;
        }
        card(ui, "", |ui| {
            self.identity_ui(ui);
            ui.horizontal(|ui| {
                ui.small("v0.1.0 · Automation");
                ui.small("1 location").on_hover_text("Settings");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let open = ui.button("Settings");
                    if open.on_hover_text(format!("Settings for {NAME}")).clicked() {
                        self.view.detail = true;
                    }
                });
            });
        });
        action
    }

    fn identity_ui(&mut self, ui: &mut Ui) {
        ui.strong(NAME);
        note(ui, "Javis603 · Local");
        ui.add_enabled_ui(self.saved.plugins_enabled, |ui| {
            let mut enabled = self.enabled();
            if switch_row(ui, "Enable Quota alerts", &mut enabled) {
                self.enable(enabled);
            }
        });
        ui.label("Desktop alerts when session quota runs low, recovers or becomes full.");
    }

    /// The review of a chosen package file.
    fn package_ui(&mut self, ui: &mut Ui) {
        if self.pending.is_some() {
            ui.spinner();
            return;
        }
        if self.review_error {
            ui.label("Could not review the package. Choose a valid local .tmplugin file.");
        }
        if self.preview.is_none() {
            return;
        }
        let mut install = None;
        let mut close = false;
        card(ui, "Review package", |ui| {
            self.preview_ui(ui);
            let ready = self.supported() && !self.installed();
            if !self.supported() {
                ui.label("This package needs a native adapter.");
            } else if !ready {
                ui.label("This plugin is already installed.");
            } else {
                note(
                    ui,
                    "Install only keeps the plugin off. You can enable it later.",
                );
            }
            ui.horizontal_wrapped(|ui| {
                close = ui.button("Cancel").clicked();
                for (label, enabled) in [("Install only", false), ("Install and enable", true)] {
                    if ui.add_enabled(ready, Button::new(label)).clicked() {
                        install = Some(enabled);
                    }
                }
            });
        });
        if let Some(enabled) = install {
            self.add(enabled);
            close = self.installed();
        }
        if close {
            self.clear_preview();
        }
    }

    fn detail_ui(&mut self, ui: &mut Ui) {
        let back = ui.button("⬅ Installed plugins").clicked();
        card(ui, "", |ui| {
            self.identity_ui(ui);
            ui.small("v0.1.0 · Automation");
        });
        card(ui, "Plugin settings", |ui| self.preferences_ui(ui));
        card(ui, "", |ui| self.uninstall_ui(ui));
        if back {
            self.leave_settings();
        }
    }

    /// Leaving the panel saves a valid threshold, like leaving its field.
    pub(super) fn close_detail(&mut self) {
        if self.view.detail
            && let Ok(value) = self.threshold_draft.trim().parse()
            && (1..=99).contains(&value)
        {
            self.change_preferences(|preferences| preferences.threshold = value);
        }
        self.view = View::default();
    }

    fn preferences_ui(&mut self, ui: &mut Ui) {
        note(ui, "Preferences provided by this plugin.");
        if !self.running() {
            note(
                ui,
                "Saved preferences take effect when the plugin is enabled.",
            );
        }
        let mut next = self.saved.preferences;
        let mut changed = switch_row(ui, "Low-quota alerts", &mut next.low_quota);
        ui.horizontal(|ui| {
            let label = ui.label("Alert below remaining (%)");
            let field = TextEdit::singleline(&mut self.threshold_draft)
                .desired_width(55.0)
                .char_limit(8);
            let field = ui.add(field).labelled_by(label.id);
            let done = field.lost_focus() || ui.input(|input| input.key_pressed(Key::Enter));
            if done && self.threshold_draft != self.saved.preferences.threshold.to_string() {
                self.threshold(self.threshold_draft.trim().parse().ok());
                next.threshold = self.saved.preferences.threshold;
            }
        });
        changed |= switch_row(ui, "Quota recovery / full alerts", &mut next.recovery);
        note(
            ui,
            "Notify when quota recovers from below the threshold or returns to 100%. Starting the plugin records the current quota without sending a recovery alert.",
        );
        if changed {
            self.change_preferences(|preferences| *preferences = next);
        }
        let mut deliver = self.saved.windows_quota_delivery;
        if switch_row(ui, "Show alerts in Codex Limits", &mut deliver) {
            self.set_delivery(deliver);
        }
        if deliver && self.running() {
            note(
                ui,
                if next.low_quota || next.recovery {
                    self.quota.status()
                } else {
                    "Choose at least one alert type."
                },
            );
        }
        let defaults = Preferences::default();
        let button = Button::new("Use defaults");
        if ui
            .add_enabled(self.saved.preferences != defaults, button)
            .clicked()
        {
            self.change_preferences(|preferences| *preferences = defaults);
        }
    }

    fn uninstall_ui(&mut self, ui: &mut Ui) {
        let Some(mut keep) = self.view.uninstall else {
            if ui.button("Uninstall").clicked() {
                self.view.uninstall = Some(true);
            }
            return;
        };
        ui.strong("Uninstall Quota alerts?");
        ui.checkbox(&mut keep, "Keep saved plugin data");
        self.view.uninstall = Some(keep);
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                self.view.uninstall = None;
            }
            if ui.button("Uninstall").clicked() {
                self.uninstall(keep);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_plugins::load;
    use crate::windows::settings_rows::drawn;
    use std::path::Path;

    fn installed(profile: &Path) -> Plugins {
        let mut plugins = Plugins::open(profile, false);
        super::super::tests::install(&mut plugins);
        plugins
    }

    #[test]
    fn an_empty_section_offers_a_local_package_and_no_plugin_controls() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.summary(), "Experimental");
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        for label in ["Installed (0)", "0 plugins", "User guide"] {
            assert!(labels.contains_key(label), "{label}: {labels:?}");
        }
        assert!(labels["Install from file"]);
        assert!(!labels.contains_key("Enable Quota alerts"));
        assert!(!labels.contains_key("Plugin type"));
    }

    #[test]
    fn switches_survive_reopening_and_a_paused_section_locks_the_plugin() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = installed(profile.path());
        assert_eq!(plugins.summary(), "Experimental · 1 of 1 on");
        plugins.enable(false);
        assert_eq!(plugins.summary(), "Experimental · 0 of 1 on");

        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.installed() && !plugins.running());
        plugins.view.detail = true;
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        let waiting = "Saved preferences take effect when the plugin is enabled.";
        assert!(labels.contains_key(waiting));
        assert!(labels["Enable Quota alerts"] && labels["Low-quota alerts"]);
        assert!(!labels["Use defaults"]);

        plugins.enable(true);
        plugins.enable_all(false);
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.summary(), "Experimental · off");
        assert!(plugins.enabled() && !plugins.running());
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        assert!(labels.contains_key("1 plugin · Paused"));
        assert!(!labels["Enable Quota alerts"]);
        assert!(labels["Settings"]);
        plugins.enable_all(true);
        assert!(Plugins::open(profile.path(), false).running());
    }

    #[test]
    fn uninstall_keeps_preferences_only_when_asked() {
        let profile = tempfile::tempdir().unwrap();
        let file = |name| profile.path().join(name);
        let history = file("quota-alerts.json");
        let others = [file("quota-alerts-fixture.json"), file("hub-profiles.json")];
        for path in others.iter().chain([&history]) {
            std::fs::write(path, "{}").unwrap();
        }
        for keep in [true, false] {
            let mut plugins = installed(profile.path());
            plugins.threshold(Some(22));
            plugins.view.detail = true;
            plugins.view.uninstall = Some(keep);
            let labels = drawn(|ui| {
                plugins.windows_settings(ui);
            });
            assert!(labels.contains_key("Uninstall Quota alerts?"));
            plugins.uninstall(keep);
            assert!(!plugins.installed() && plugins.view.uninstall.is_none());
            let saved = load(&plugins.settings_path).unwrap();
            assert_eq!(saved.preferences.threshold, if keep { 22 } else { 10 });
            assert_eq!(history.exists(), keep);
            assert!(others.iter().all(|path| path.exists()));
        }
        // Without an alert so far there is nothing to delete.
        let mut plugins = installed(profile.path());
        plugins.uninstall(false);
        assert!(plugins.settings_error.is_none());
    }

    #[test]
    fn a_generated_package_installs_only_when_its_digest_is_supported() {
        let profile = tempfile::tempdir().unwrap();
        let package = serde_json::json!({
            "format": 2,
            "manifest": {
                "tmApi": 1, "id": "quota-alerts", "version": "0.1.0",
                "name": {"en": "Quota alerts"}, "ui": "ui.mjs", "files": ["ui.mjs"],
                "views": [{"id": "panel", "surfaces": ["settings"]}],
            },
            "files": {"ui.mjs": "Ly8gZml4dHVyZQ=="},
        });
        let mut plugins = Plugins::open(profile.path(), false);
        let report = crate::plugin_package::inspect(package.to_string().as_bytes()).unwrap();
        plugins.preview = Some(report);
        let draw = |plugins: &mut Plugins| {
            drawn(|ui| {
                plugins.windows_settings(ui);
            })
        };
        // The name and ID match, but the content is not the reviewed plugin.
        let labels = draw(&mut plugins);
        assert!(labels.contains_key("This package needs a native adapter."));
        assert!(!labels["Install only"] && !labels["Install and enable"]);
        plugins.add(true);
        assert!(!plugins.installed());

        plugins.preview.as_mut().unwrap().content_digest = super::super::QUOTA_ALERTS_DIGEST.into();
        let labels = draw(&mut plugins);
        assert!(labels["Install only"] && labels["Install and enable"]);
        plugins.add(false);
        assert!(plugins.installed() && !plugins.running());
        assert!(!draw(&mut plugins)["Install only"]);
    }

    #[test]
    fn a_threshold_is_saved_when_the_panel_closes_and_an_invalid_one_is_not() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = installed(profile.path());
        for (draft, saved) in [("35", 35), ("0", 35), ("many", 35)] {
            plugins.view.detail = true;
            plugins.threshold_draft = draft.to_owned();
            plugins.leave_settings();
            assert!(!plugins.view.detail);
            assert_eq!(plugins.threshold_draft, "35");
            let reopened = Plugins::open(profile.path(), false);
            assert_eq!(reopened.saved.preferences.threshold, saved);
        }
    }

    #[test]
    fn a_filter_hides_plugins_of_another_type() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = installed(profile.path());
        for (kind, shown) in [(0, true), (1, false), (AUTOMATION, true)] {
            plugins.view.kind = kind;
            let labels = drawn(|ui| {
                plugins.windows_settings(ui);
            });
            assert_eq!(labels.contains_key("Enable Quota alerts"), shown);
            assert_eq!(labels.contains_key("No matching plugins."), !shown);
        }
    }
}
