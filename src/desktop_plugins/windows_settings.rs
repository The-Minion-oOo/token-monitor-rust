//! Settings → Plugins on Windows.

use super::{PageAction, Plugins, Preferences};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::rows::{self, Side, card, note, rule, switch_row};
use crate::desktop_look::{Look, icons, paint};
use crate::plugin_package::QUOTA_ALERTS;
use eframe::egui::{
    self, Align, Button, Color32, Key, Layout, Rect, RichText, Role, Sense, Stroke, TextStyle, Ui,
    WidgetInfo, vec2,
};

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
    /// The section summary. A badge beside the title says the plugin API may change.
    pub(crate) fn summary(&self) -> &'static str {
        match (self.installed(), self.saved.plugins_enabled, self.running()) {
            (false, ..) => "",
            (_, false, _) => "Off",
            (_, _, true) => "1 of 1 on",
            (_, _, false) => "0 of 1 on",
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
        let look = Look::of(ui);
        egui::Frame::new()
            .fill(look.overlay(0.035))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(phrase(ui, "Customize Token Monitor to suit your needs."));
                ui.add_space(6.0);
                note(
                    ui,
                    "The plugin API is experimental and may change. Token Monitor Rust runs its own version of each supported plugin, so code inside a package never runs.",
                );
                ui.add_space(9.0);
                let guide = RichText::new(phrase(ui, "User guide ↗")).small();
                let guide = ui.hyperlink_to(guide, GUIDE);
                let name = phrase(ui, "User guide");
                ui.ctx()
                    .accesskit_node_builder(guide.id, |node| node.set_label(name));
            });
        ui.add_space(6.0);
        let installed = self.installed();
        self.navigation_ui(ui, &mut action);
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
        let menu = rows::combo("Plugin type", phrase(ui, TYPES[self.view.kind]));
        let menu = menu.width(ui.available_width()).show_ui(ui, |ui| {
            for (kind, name) in TYPES.into_iter().enumerate() {
                ui.selectable_value(&mut self.view.kind, kind, phrase(ui, name));
            }
        });
        let name = phrase(ui, "Plugin type");
        ui.ctx()
            .accesskit_node_builder(menu.response.id, |node| node.set_label(name));
        ui.add_space(14.0);
        if ![0, AUTOMATION].contains(&self.view.kind) {
            note(ui, "No matching plugins.");
            return action;
        }
        self.identity_ui(ui);
        ui.horizontal(|ui| {
            let location = RichText::new(phrase(ui, "1 location"))
                .small()
                .color(look.muted);
            ui.label(location).on_hover_text(phrase(ui, "Settings"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (icon, side) = (icons::CHEVRON_RIGHT, Side::Right);
                let open = rows::text_button(ui, icon, side, "Settings", look.muted);
                if open
                    .on_hover_text(fill(ui, "Settings for {name}", &[("name", &NAME)]))
                    .clicked()
                {
                    self.view.detail = true;
                }
            });
        });
        ui.add_space(7.0);
        action
    }

    /// The Installed tab, and the actions for every plugin at its right.
    fn navigation_ui(&mut self, ui: &mut Ui, action: &mut Option<PageAction>) {
        let look = Look::of(ui);
        let installed = u8::from(self.installed());
        let row = ui.horizontal_wrapped(|ui| {
            let label = format!("{} ({installed})", phrase(ui, "Installed"));
            let tab = ui
                .horizontal(|ui| {
                    ui.label(phrase(ui, "Installed"));
                    note(ui, installed.to_string());
                })
                .response
                .rect;
            let (_, name) = ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover());
            name.widget_info(|| WidgetInfo::labeled(Role::Label, true, &label));
            let count = phrase(ui, ["0 plugins", "1 plugin"][usize::from(installed)]);
            if self.saved.plugins_enabled {
                let (_, status) = ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover());
                status.widget_info(|| WidgetInfo::labeled(Role::Label, true, count));
            } else {
                note(ui, format!("{count} · {}", phrase(ui, "Paused")));
            }
            let import = phrase(ui, "Install from file");
            rows::row_end(ui, rows::text_width(ui, import) + 50.0, |ui| {
                rows::more_menu(ui, "More plugin actions", |ui| {
                    let mut enabled = self.saved.plugins_enabled;
                    if switch_row(ui, "Enable plugins", &mut enabled) {
                        self.enable_all(enabled);
                    }
                    if ui.button(phrase(ui, "Reload")).clicked() {
                        self.reload();
                        ui.close();
                    }
                });
                let import = RichText::new(import).color(look.muted);
                let import = Button::new(import).frame_when_inactive(false);
                if ui.add_enabled(self.pending.is_none(), import).clicked() {
                    *action = Some(PageAction::Choose);
                }
            });
            tab
        });
        let bottom = row.response.rect.bottom() + 5.0;
        let width = row.response.rect.left()..=ui.max_rect().right();
        let painter = ui.painter();
        painter.hline(width, bottom, Stroke::new(1.0, look.line(0.14)));
        painter.hline(row.inner.x_range(), bottom, Stroke::new(2.0, look.text));
        ui.add_space(13.0);
    }

    fn identity_ui(&mut self, ui: &mut Ui) {
        let look = Look::of(ui);
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 34.0;
            ui.horizontal(|ui| {
                let (art, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                paint_icon(ui, art);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().interact_size.y = 16.0;
                    let size = TextStyle::Body.resolve(ui.style()).size * 1.18;
                    ui.label(rows::heading(ui, NAME).size(size));
                    ui.horizontal(|ui| {
                        note(ui, "Javis603");
                        let line = look.line(0.18);
                        rows::tag(
                            ui,
                            phrase(ui, "Local"),
                            3,
                            Color32::TRANSPARENT,
                            line,
                            look.muted,
                        );
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(self.saved.plugins_enabled, |ui| {
                        let mut enabled = self.enabled();
                        if rows::switch(ui, "Enable Quota alerts", &mut enabled) {
                            self.enable(enabled);
                        }
                    });
                });
            });
        });
        ui.add_space(5.0);
        let about = "Desktop alerts when session quota runs low, recovers or becomes full.";
        ui.label(RichText::new(phrase(ui, about)).color(look.muted));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let revision = self.installed_revision().unwrap_or_default();
            note(ui, format!("v{}", QUOTA_ALERTS[revision].version));
            let kind = if ui.visuals().dark_mode {
                Color32::from_rgb(139, 202, 185)
            } else {
                Color32::from_rgb(34, 107, 92)
            };
            ui.label(RichText::new(phrase(ui, "Automation")).small().color(kind));
        });
    }

    /// The review of a chosen package file.
    fn package_ui(&mut self, ui: &mut Ui) {
        if self.pending.is_some() {
            ui.spinner();
            return;
        }
        if self.review_error {
            ui.label(phrase(
                ui,
                "Could not review the package. Choose a valid local .tmplugin file.",
            ));
        }
        if self.preview.is_none() {
            return;
        }
        let mut install = None;
        let mut update = false;
        let mut close = false;
        card(ui, "Review package", |ui| {
            self.preview_ui(ui);
            let ready = self.supported() && !self.installed();
            let newer = self.update_available();
            if !self.supported() {
                ui.label(phrase(ui, "This package needs a native adapter."));
            } else if newer {
                note(
                    ui,
                    "Enabled plugins resume after updating; disabled plugins stay off.",
                );
            } else if !ready {
                ui.label(phrase(ui, "This plugin is already installed."));
            } else {
                note(
                    ui,
                    "Install only keeps the plugin off. You can enable it later.",
                );
            }
            ui.horizontal_wrapped(|ui| {
                close = ui.button(phrase(ui, "Cancel")).clicked();
                if newer {
                    update = ui.button(phrase(ui, "Update")).clicked();
                    return;
                }
                for (label, enabled) in [("Install only", false), ("Install and enable", true)] {
                    if ui
                        .add_enabled(ready, Button::new(phrase(ui, label)))
                        .clicked()
                    {
                        install = Some(enabled);
                    }
                }
            });
        });
        if let Some(enabled) = install {
            self.add(enabled);
            close = self.installed();
        }
        if update {
            self.update();
            close = !self.update_available();
        }
        if close {
            self.clear_preview();
        }
    }

    fn detail_ui(&mut self, ui: &mut Ui) {
        let text = Look::of(ui).text;
        let (icon, side) = (icons::CHEVRON_LEFT, Side::Left);
        let back = rows::text_button(ui, icon, side, "Installed plugins", text).clicked();
        rule(ui);
        self.identity_ui(ui);
        ui.add_space(6.0);
        card(ui, "Plugin settings", |ui| self.preferences_ui(ui));
        self.uninstall_ui(ui);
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
        rows::row(ui, "Alert below remaining (%)", None, 60.0, |ui, title| {
            let field = rows::text_edit(&mut self.threshold_draft)
                .desired_width(44.0)
                .char_limit(8);
            let field = ui.add(field).labelled_by(title);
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
        let button = Button::new(phrase(ui, "Use defaults"));
        if ui
            .add_enabled(self.saved.preferences != defaults, button)
            .clicked()
        {
            self.change_preferences(|preferences| *preferences = defaults);
        }
    }

    fn uninstall_ui(&mut self, ui: &mut Ui) {
        let Some(mut keep) = self.view.uninstall else {
            if ui.button(phrase(ui, "Uninstall")).clicked() {
                self.view.uninstall = Some(true);
            }
            return;
        };
        ui.strong(phrase(ui, "Uninstall Quota alerts?"));
        ui.checkbox(&mut keep, phrase(ui, "Keep saved plugin data"));
        self.view.uninstall = Some(keep);
        ui.horizontal(|ui| {
            if ui.button(phrase(ui, "Cancel")).clicked() {
                self.view.uninstall = None;
            }
            if ui.button(phrase(ui, "Uninstall")).clicked() {
                self.uninstall(keep);
            }
        });
    }
}

/// The plugin's own icon on the plate every plugin icon gets.
fn paint_icon(ui: &Ui, plate: Rect) {
    let painter = ui.painter();
    painter.rect_filled(plate, 8, Look::of(ui).overlay(0.06));
    let art = Rect::from_center_size(plate.center(), vec2(26.0, 26.0));
    let unit = art.width() / 64.0;
    let at = |x: f32, y: f32| art.min + vec2(x, y) * unit;
    let dark = Color32::from_rgb(32, 40, 50);
    let tile = Rect::from_min_max(at(2.0, 2.0), at(62.0, 62.0));
    painter.rect_filled(tile, 14.0 * unit, dark);
    paint(painter, icons::BELL, art, Color32::from_rgb(237, 241, 245));
    painter.circle_filled(at(46.0, 18.0), 9.0 * unit, dark);
    let mark = Color32::from_rgb(245, 183, 90);
    painter.circle_filled(at(46.0, 18.0), 7.0 * unit, mark);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::drawn;
    use crate::desktop_plugins::load;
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
        assert_eq!(plugins.summary(), "");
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
        assert_eq!(plugins.summary(), "1 of 1 on");
        plugins.enable(false);
        assert_eq!(plugins.summary(), "0 of 1 on");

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
        assert_eq!(plugins.summary(), "Off");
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

        plugins.preview.as_mut().unwrap().content_digest = QUOTA_ALERTS[0].digest.into();
        let labels = draw(&mut plugins);
        assert!(labels["Install only"] && labels["Install and enable"]);
        plugins.add(false);
        assert!(plugins.installed() && !plugins.running());
        assert!(!draw(&mut plugins)["Install only"]);
    }

    #[test]
    fn an_older_installation_keeps_working_and_takes_the_newer_package() {
        let profile = tempfile::tempdir().unwrap();
        // The file as an earlier version saved it.
        let saved = serde_json::json!({
            "version": 1, "revision": 4,
            "quotaAlerts": {"digest": QUOTA_ALERTS[0].digest, "placement": "settings", "enabled": true},
            "preferences": {"lowQuota": true, "threshold": 22, "recovery": false},
            "windowsQuotaDelivery": true, "pluginsEnabled": true,
        });
        std::fs::write(profile.path().join("plugins.json"), saved.to_string()).unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.running() && plugins.saved.windows_quota_delivery);
        let draw = |plugins: &mut Plugins| {
            drawn(|ui| {
                plugins.windows_settings(ui);
            })
        };
        assert!(draw(&mut plugins).contains_key("v0.1.0"));

        let package = serde_json::json!({
            "format": 2,
            "manifest": {
                "tmApi": 1, "id": "quota-alerts", "version": "0.1.1",
                "name": {"en": "Quota alerts"}, "ui": "ui.mjs", "files": ["ui.mjs"],
            },
            "files": {"ui.mjs": "Ly8gZml4dHVyZQ=="},
        });
        let mut report = crate::plugin_package::inspect(package.to_string().as_bytes()).unwrap();
        report.content_digest = QUOTA_ALERTS[1].digest.into();
        plugins.preview = Some(report);
        let labels = draw(&mut plugins);
        assert!(labels["Update"] && !labels.contains_key("Install only"));
        plugins.update();
        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.running() && plugins.saved.windows_quota_delivery);
        assert_eq!(plugins.saved.preferences.threshold, 22);
        assert!(draw(&mut plugins).contains_key("v0.1.1"));
        // The older package doesn't replace the newer one.
        assert!(!plugins.update_available());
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
