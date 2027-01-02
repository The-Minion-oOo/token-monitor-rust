//! Settings → Plugins.

use super::model_intelligence::ADDRESS;
use super::{Plugin, Plugins, Preferences};
use crate::desktop_locale::{Language, fill, phrase};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::rows::{self, Side, card, note, rule, switch_row};
use crate::desktop_look::{Look, icons, paint};
use eframe::egui::{
    self, Align, Button, Color32, Key, Layout, Rect, RichText, Sense, Stroke, TextStyle, Ui, vec2,
};

const GUIDE: &str =
    "https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/PLUGIN_COMPATIBILITY.md";
const UPDATES: &str = "Look for newer model scores online";
const QUESTION: &str = "What may Model Intelligence do?";
const USAGE: &str = "Use my totals by model";
/// The two ways to show the balance of OpenAI API Credits.
const CREDITS: [&str; 2] = ["Progress bar and balance", "Balance only"];

impl Plugin {
    fn name(self) -> &'static str {
        match self {
            Self::ModelIntelligence => "Model Intelligence",
            Self::QuotaAlerts => "Quota alerts",
            Self::OpenAiCredits => "OpenAI API Credits",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Self::ModelIntelligence => {
                "Explore model scores, compare API rates and find the best results within a budget."
            }
            Self::QuotaAlerts => {
                "Desktop alerts when session quota runs low, recovers or becomes full."
            }
            Self::OpenAiCredits => {
                "Shows what is left of your OpenAI API credits, with a session that you paste."
            }
        }
    }

    /// Its type and the color of that type.
    fn kind(self, dark: bool) -> (&'static str, Color32) {
        let rgb = Color32::from_rgb;
        match self {
            Self::ModelIntelligence if dark => ("Pages", rgb(188, 165, 216)),
            Self::ModelIntelligence => ("Pages", rgb(115, 86, 135)),
            Self::QuotaAlerts if dark => ("Automation", rgb(139, 202, 185)),
            Self::QuotaAlerts => ("Automation", rgb(34, 107, 92)),
            Self::OpenAiCredits if dark => ("Limits", rgb(143, 184, 222)),
            Self::OpenAiCredits => ("Limits", rgb(47, 98, 143)),
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    detail: Option<Plugin>,
    /// Whether the question about deleting the saved data is open.
    forget: bool,
    /// Whether Model Intelligence asks what it may do.
    consent: bool,
    /// The switch for the usage beside that question.
    usage: bool,
}

/// The answer about the updates.
enum Answer {
    Cancel,
    /// Enables the plugin with or without the updates.
    Enable(bool),
}

impl Plugins {
    /// The section summary: how many plugins run.
    pub(crate) fn summary(&self, language: Language) -> String {
        let running = |plugin: &&Plugin| self.running(**plugin);
        match Plugin::ALL.iter().filter(running).count() {
            0 => language.phrase("Off").to_lowercase(),
            on => {
                let count = Plugin::ALL.len();
                language.fill("{on} of {count} on", &[("on", &on), ("count", &count)])
            }
        }
    }

    pub(crate) fn windows_settings(&mut self, ui: &mut Ui) {
        if self.safe_mode {
            note(ui, "Plugins are off for this launch.");
            return;
        }
        // Without its file nothing can be switched or saved.
        ui.add_enabled_ui(self.valid_settings, |ui| match self.view.detail {
            Some(plugin) => self.detail_ui(ui, plugin),
            None => self.list_ui(ui),
        });
        self.settings_feedback(ui);
        self.settings_drawn = true;
    }

    fn list_ui(&mut self, ui: &mut Ui) {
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
                    "These plugins are built in. Each one is off until you turn it on.",
                );
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    let guide = RichText::new(phrase(ui, "User guide ↗")).small();
                    let guide = ui.hyperlink_to(guide, GUIDE);
                    let name = phrase(ui, "User guide");
                    ui.ctx()
                        .accesskit_node_builder(guide.id, |node| node.set_label(name));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
                        if !self.saved.plugins_enabled {
                            note(ui, "Paused");
                        }
                    });
                });
            });
        ui.add_space(12.0);
        for (index, plugin) in Plugin::ALL.into_iter().enumerate() {
            if index > 0 {
                rule(ui);
            }
            ui.push_id(plugin.id(), |ui| self.identity_ui(ui, plugin, true));
            ui.add_space(7.0);
        }
    }

    /// The icon, name, switch and purpose of a plugin. The `list` also opens its settings.
    fn identity_ui(&mut self, ui: &mut Ui, plugin: Plugin, list: bool) {
        let look = Look::of(ui);
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 34.0;
            ui.horizontal(|ui| {
                let (plate, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                paint_icon(ui, plate, plugin);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width() - 44.0);
                    ui.spacing_mut().interact_size.y = 16.0;
                    let size = TextStyle::Body.resolve(ui.style()).size * 1.18;
                    ui.label(rows::heading(ui, phrase(ui, plugin.name())).size(size));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Javis603").small().color(look.muted));
                        let (kind, color) = plugin.kind(ui.visuals().dark_mode);
                        ui.label(RichText::new(phrase(ui, kind)).small().color(color));
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(self.saved.plugins_enabled, |ui| {
                        let mut enabled = self.enabled(plugin);
                        let label = named(ui, "Enable {name}", plugin);
                        if rows::switch(ui, &label, &mut enabled) {
                            self.view.consent = self.asks(plugin, enabled);
                            if self.view.consent {
                                self.view.usage = self.saved.model_usage;
                            } else {
                                self.enable(plugin, enabled);
                            }
                        }
                    });
                });
            });
        });
        ui.add_space(5.0);
        ui.label(RichText::new(phrase(ui, plugin.about())).color(look.muted));
        if plugin == Plugin::ModelIntelligence && self.view.consent {
            ui.add_space(6.0);
            let answer = consent_ui(ui, &mut self.view.usage);
            if let Some(Answer::Enable(updates)) = answer {
                self.enable_models(updates, self.view.usage);
            }
            self.view.consent = answer.is_none();
        }
        if list {
            // Without the line around it, it would take the whole height that is left.
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (icon, side) = (icons::CHEVRON_RIGHT, Side::Right);
                    let open = rows::text_button(ui, icon, side, "Settings", look.muted);
                    let open = open.on_hover_text(named(ui, "Settings for {name}", plugin));
                    if open.clicked() {
                        self.open_detail(plugin);
                    }
                });
            });
        }
    }

    /// Whether enabling a plugin needs an answer about what it may do first.
    fn asks(&self, plugin: Plugin, enable: bool) -> bool {
        enable && plugin == Plugin::ModelIntelligence && !self.saved.model_asked
    }

    pub(super) fn open_detail(&mut self, plugin: Plugin) {
        self.view = View {
            detail: Some(plugin),
            ..View::default()
        };
    }

    fn detail_ui(&mut self, ui: &mut Ui, plugin: Plugin) {
        let text = Look::of(ui).text;
        let (icon, side) = (icons::CHEVRON_LEFT, Side::Left);
        let back = rows::text_button(ui, icon, side, "Plugins", text).clicked();
        rule(ui);
        self.identity_ui(ui, plugin, false);
        ui.add_space(6.0);
        card(ui, "Plugin settings", |ui| match plugin {
            Plugin::ModelIntelligence => self.models_ui(ui),
            Plugin::QuotaAlerts => self.preferences_ui(ui),
            Plugin::OpenAiCredits => self.credits_ui(ui),
        });
        self.forget_ui(ui, plugin);
        if back {
            self.leave_settings();
        }
    }

    /// Leaving the panel saves a valid threshold, like leaving its field.
    pub(super) fn close_detail(&mut self) {
        if self.view.detail == Some(Plugin::QuotaAlerts)
            && let Ok(value) = self.threshold_draft.trim().parse()
            && (1..=99).contains(&value)
            && value != self.saved.preferences.threshold
        {
            self.change_preferences(|preferences| preferences.threshold = value);
        }
        self.view = View::default();
    }

    fn preferences_ui(&mut self, ui: &mut Ui) {
        note(ui, "Preferences provided by this plugin.");
        if !self.running(Plugin::QuotaAlerts) {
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
        let mut page = self.saved.windows_quota_delivery;
        let mut deliver = self.saved.quota_notifications;
        if changed {
            let now = self.saved.preferences;
            let first = next.low_quota && !now.low_quota || next.recovery && !now.recovery;
            self.change_preferences(|preferences| *preferences = next);
            // An alert that shows nowhere would do nothing.
            if first && !page && !deliver {
                deliver = true;
                self.set_delivery(page, deliver);
            }
        }
        let moved = switch_row(ui, "Show alerts in Codex Limits", &mut page);
        if switch_row(ui, "Show alerts as Windows notifications", &mut deliver) || moved {
            self.set_delivery(page, deliver);
        }
        note(
            ui,
            "Follows the session window of every account in AI Tool Limits while the app runs, also in the background. Each window sends an alert once.",
        );
        if !self.notifies {
            note(
                ui,
                "Notifications need the tray icon. Turn it on under System Tray.",
            );
        } else if deliver && self.running(Plugin::QuotaAlerts) {
            note(
                ui,
                if next.low_quota || next.recovery {
                    self.quota.status()
                } else {
                    "Choose at least one alert type."
                },
            );
        }
        let test = Button::new(phrase(ui, "Send test notification"));
        if ui.add_enabled(self.notifies, test).clicked() {
            self.test = true;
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

    fn credits_ui(&mut self, ui: &mut Ui) {
        let mut only = self.saved.credits_as_balance;
        rows::row(ui, "Balance display", None, 190.0, |ui, title| {
            let shown = phrase(ui, CREDITS[usize::from(only)]);
            let menu = rows::combo("Balance display", shown).width(ui.available_width());
            let menu = menu.show_ui(ui, |ui| {
                for (value, name) in [false, true].into_iter().zip(CREDITS) {
                    ui.selectable_value(&mut only, value, phrase(ui, name));
                }
            });
            menu.response.labelled_by(title);
        });
        if only != self.saved.credits_as_balance {
            self.edit_plugin(Plugin::OpenAiCredits, |saved| {
                saved.credits_as_balance = only
            });
        }
        note(
            ui,
            "The bar counts the credits you can use now. The balance stands alone when OpenAI doesn't say how much there was.",
        );
        note(
            ui,
            "Turn on OpenAI under AI Tool Limits and save your session there. Nothing is asked before that. The balance stays on this computer.",
        );
    }

    fn models_ui(&mut self, ui: &mut Ui) {
        let mut updates = self.saved.model_updates;
        if switch_row(ui, UPDATES, &mut updates) {
            self.edit_plugin(Plugin::ModelIntelligence, |saved| {
                saved.model_updates = updates
            });
        }
        updates_note(ui);
        rule(ui);
        let mut usage = self.saved.model_usage;
        if usage_switch(ui, &mut usage) {
            self.edit_plugin(Plugin::ModelIntelligence, |saved| saved.model_usage = usage);
        }
    }

    /// The button that deletes what a plugin saved, once there is something.
    fn forget_ui(&mut self, ui: &mut Ui, plugin: Plugin) {
        if !self.has(plugin) {
            return;
        }
        if !self.view.forget {
            self.view.forget = ui.button(phrase(ui, "Delete saved data")).clicked();
            return;
        }
        ui.strong(named(
            ui,
            "Turn off {name} and delete its saved data?",
            plugin,
        ));
        ui.horizontal(|ui| {
            if ui.button(phrase(ui, "Cancel")).clicked() {
                self.view.forget = false;
            }
            if ui.button(phrase(ui, "Delete")).clicked() {
                self.forget(plugin);
            }
        });
    }
}

/// What the switch for newer scores allows.
fn updates_note(ui: &mut Ui) {
    let terms = "While its page is open, the plugin reads newer scores from {address}, at most once an hour. It uses your proxy setting and sends nothing about you or your usage. Without this, the page shows the scores that came with the app and their date.";
    note(ui, fill(ui, terms, &[("address", &ADDRESS)]));
}

/// The switch for the user's own usage and what it allows.
fn usage_switch(ui: &mut Ui, allowed: &mut bool) -> bool {
    let changed = switch_row(ui, USAGE, allowed);
    let terms = "For My models and the cost estimate, the plugin reads how many tokens each model used in the chosen period. It never gets sessions, projects, prompts or device names, and the totals stay on this computer.";
    note(ui, phrase(ui, terms));
    changed
}

/// Asks about the updates and the usage before Model Intelligence is enabled.
fn consent_ui(ui: &mut Ui, usage: &mut bool) -> Option<Answer> {
    let mut answer = None;
    let look = Look::of(ui);
    egui::Frame::new()
        .fill(look.overlay(0.035))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(phrase(ui, QUESTION));
            ui.add_space(4.0);
            ui.label(phrase(ui, UPDATES));
            updates_note(ui);
            ui.add_space(6.0);
            usage_switch(ui, usage);
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (label, value) in [
                    ("Cancel", Answer::Cancel),
                    ("Enable without updates", Answer::Enable(false)),
                    ("Allow and enable", Answer::Enable(true)),
                ] {
                    if ui.button(phrase(ui, label)).clicked() {
                        answer = Some(value);
                    }
                }
            });
        });
    answer
}

fn named(ui: &Ui, text: &str, plugin: Plugin) -> String {
    fill(ui, text, &[("name", &phrase(ui, plugin.name()))])
}

/// The plugin's own icon on the plate every plugin icon gets.
fn paint_icon(ui: &Ui, plate: Rect, plugin: Plugin) {
    let painter = ui.painter();
    painter.rect_filled(plate, 8, Look::of(ui).overlay(0.06));
    if plugin == Plugin::OpenAiCredits {
        let color = Look::of(ui).text;
        marks::paint(ui, Mark::Provider("openai"), plate.center(), 22.0, color);
        return;
    }
    let art = Rect::from_center_size(plate.center(), vec2(26.0, 26.0));
    let unit = art.width() / 64.0;
    let at = |x: f32, y: f32| art.min + vec2(x, y) * unit;
    if plugin == Plugin::ModelIntelligence {
        painter.rect_filled(art, 16.0 * unit, Color32::from_rgb(22, 51, 69));
        let line = [(10.0, 46.0), (25.0, 26.0), (39.0, 32.0), (54.0, 14.0)];
        let line = line.map(|(x, y)| at(x, y)).to_vec();
        let stroke = Stroke::new(5.0 * unit, Color32::from_rgb(102, 230, 202));
        painter.line(line, stroke);
        let (near, far) = (
            Color32::from_rgb(230, 255, 251),
            Color32::from_rgb(129, 159, 253),
        );
        for (x, y, radius, color) in [
            (25.0, 26.0, 5.0, near),
            (39.0, 32.0, 5.0, near),
            (25.0, 47.0, 4.0, far),
            (48.0, 42.0, 4.0, far),
        ] {
            painter.circle_filled(at(x, y), radius * unit, color);
        }
        return;
    }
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
    use crate::desktop_look::rows::{clicked, drawn};
    use crate::desktop_plugins::model_intelligence::{Reading, tests::wait_for};
    use crate::desktop_plugins::{DashboardPage, load};
    use eframe::egui::Context;

    fn labels(plugins: &mut Plugins) -> std::collections::HashMap<String, bool> {
        drawn(|ui| plugins.windows_settings(ui))
            .into_iter()
            .collect()
    }

    fn click(plugins: &mut Plugins, name: &str) {
        clicked(Some(name), |ui| plugins.windows_settings(ui));
    }

    #[test]
    fn a_new_profile_lists_every_plugin_and_runs_none() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.summary(Language::English), "off");
        let shown = labels(&mut plugins);
        for plugin in Plugin::ALL {
            assert!(shown[&format!("Enable {}", plugin.name())]);
            assert!(!plugins.running(plugin) && !plugins.enabled(plugin));
        }
        assert_eq!(plugins.credits(), None);
        assert_eq!(plugins.dashboard_pages(), []);
        assert!(!plugins.alerts() && !plugins.watches(true));
        // Looking at every plugin saves nothing.
        for plugin in Plugin::ALL {
            plugins.open_detail(plugin);
            let shown = labels(&mut plugins);
            assert!(shown["Plugins"] && !shown.contains_key("Settings"));
            assert!(!shown.contains_key("Delete saved data"));
            plugins.leave_settings();
        }
        assert!(!plugins.settings_path.exists());
    }

    #[test]
    fn a_choice_made_first_is_kept_without_turning_the_plugin_on() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.set_delivery(true, true);
        plugins.change_preferences(|preferences| preferences.low_quota = true);
        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.valid_settings && plugins.saved.quota_notifications);
        assert!(!plugins.enabled(Plugin::QuotaAlerts) && !plugins.alerts());
        click(&mut plugins, "Enable Quota alerts");
        assert!(plugins.alerts() && plugins.saved.preferences.low_quota);
        assert_eq!(plugins.summary(Language::English), "1 of 3 on");
    }

    #[test]
    fn switches_survive_reopening_and_a_pause_locks_them() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::QuotaAlerts, true);
        plugins.enable(Plugin::OpenAiCredits, true);
        assert_eq!(plugins.summary(Language::English), "2 of 3 on");
        plugins.enable(Plugin::QuotaAlerts, false);

        let mut plugins = Plugins::open(profile.path(), false);
        assert!(!plugins.running(Plugin::QuotaAlerts) && plugins.running(Plugin::OpenAiCredits));
        plugins.open_detail(Plugin::QuotaAlerts);
        let shown = labels(&mut plugins);
        let waiting = "Saved preferences take effect when the plugin is enabled.";
        assert!(shown.contains_key(waiting));
        assert!(shown["Enable Quota alerts"] && shown["Low-quota alerts"]);
        assert!(!shown["Use defaults"]);

        plugins.leave_settings();
        plugins.enable_all(false);
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.summary(Language::English), "off");
        assert!(plugins.enabled(Plugin::OpenAiCredits) && !plugins.running(Plugin::OpenAiCredits));
        let shown = labels(&mut plugins);
        assert!(shown.contains_key("Paused") && !shown["Enable OpenAI API Credits"]);
        assert!(shown["Settings"]);
        plugins.enable_all(true);
        assert!(Plugins::open(profile.path(), false).running(Plugin::OpenAiCredits));
    }

    #[test]
    fn deleting_the_saved_data_asks_first_and_leaves_the_other_files() {
        let profile = tempfile::tempdir().unwrap();
        let file = |name| profile.path().join(name);
        let history = file("quota-alerts.json");
        let others = [file("quota-alerts-fixture.json"), file("hub-profiles.json")];
        for path in others.iter().chain([&history]) {
            std::fs::write(path, "{}").unwrap();
        }
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::QuotaAlerts, true);
        plugins.threshold(Some(22));
        plugins.open_detail(Plugin::QuotaAlerts);
        plugins.threshold_draft = "35".into();
        click(&mut plugins, "Delete saved data");
        assert!(plugins.running(Plugin::QuotaAlerts) && history.exists());
        click(&mut plugins, "Cancel");
        assert!(!labels(&mut plugins).contains_key("Cancel"));
        click(&mut plugins, "Delete saved data");
        click(&mut plugins, "Delete");
        assert!(!plugins.running(Plugin::QuotaAlerts) && plugins.view.detail.is_none());
        assert!(plugins.settings_error.is_none());
        plugins.leave_settings();
        let saved = load(&plugins.settings_path).unwrap();
        assert!(saved.quota_alerts.is_none() && saved.preferences == Preferences::default());
        assert!(!history.exists() && others.iter().all(|path| path.exists()));
        // Without an alert so far there is no history to delete.
        plugins.enable(Plugin::QuotaAlerts, true);
        plugins.forget(Plugin::QuotaAlerts);
        assert!(plugins.settings_error.is_none());
    }

    #[test]
    fn a_plugin_that_an_earlier_version_installed_keeps_its_choices() {
        let profile = tempfile::tempdir().unwrap();
        let file = profile.path().join("plugins.json");
        // One of them names a package that no version of the app knows.
        let saved = serde_json::json!({
            "version": 1, "revision": 4,
            "quotaAlerts": {"digest": "f".repeat(64), "placement": "settings", "enabled": true},
            "modelIntelligence": {"digest": "0", "placement": "dashboardPage", "enabled": false},
            "preferences": {"lowQuota": true, "threshold": 22, "recovery": false},
            "quotaNotifications": true, "pluginsEnabled": true,
        });
        std::fs::write(&file, saved.to_string()).unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.running(Plugin::QuotaAlerts) && plugins.saved.quota_notifications);
        assert!(!plugins.running(Plugin::ModelIntelligence));
        assert_eq!(plugins.summary(Language::English), "1 of 3 on");
        plugins.enable(Plugin::QuotaAlerts, false);
        plugins.enable(Plugin::OpenAiCredits, true);

        // An earlier version still finds the package and the place it asks for.
        let saved: serde_json::Value = profile_json(&file);
        assert_eq!(saved["quotaAlerts"]["digest"], "f".repeat(64));
        assert_eq!(saved["openaiCredits"]["placement"], "settings");
        assert_eq!(saved["openaiCredits"]["digest"].as_str().unwrap().len(), 64);
        assert_eq!(saved["preferences"]["threshold"], 22);
    }

    fn profile_json(file: &std::path::Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
    }

    #[test]
    fn a_threshold_is_saved_when_the_panel_closes_and_an_invalid_one_is_not() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        for (draft, saved) in [("35", 35), ("0", 35), ("many", 35)] {
            plugins.open_detail(Plugin::QuotaAlerts);
            plugins.threshold_draft = draft.to_owned();
            plugins.leave_settings();
            assert!(plugins.view.detail.is_none());
            assert_eq!(plugins.threshold_draft, "35");
            let reopened = Plugins::open(profile.path(), false);
            assert_eq!(reopened.saved.preferences.threshold, saved);
        }
    }

    #[test]
    fn unreadable_settings_lock_every_switch() {
        let profile = tempfile::tempdir().unwrap();
        std::fs::write(profile.path().join("plugins.json"), "{broken").unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        let shown = labels(&mut plugins);
        assert!(!shown["Enable Quota alerts"] && shown["Reload plugin settings"]);
        assert!(shown.contains_key("Could not read plugin settings."));
    }

    #[test]
    fn model_intelligence_shows_the_scores_of_the_app_and_leaves_nothing_in_memory() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        let ctx = Context::default();
        assert!(plugins.watch_models(true, &ctx).is_none());
        plugins.enable_models(false, false);
        assert!(plugins.watch_models(false, &ctx).is_none());
        let reading = wait_for(|| plugins.watch_models(true, &ctx));
        let Reading::Ready(status) = reading else {
            panic!("the scores can't be read")
        };
        assert!(status.scores.models.len() > 50 && !status.online);
        plugins.enable(Plugin::ModelIntelligence, false);
        assert!(plugins.watch_models(true, &ctx).is_none());
        assert_eq!(std::sync::Arc::strong_count(&status), 1);
    }

    #[test]
    fn model_intelligence_asks_before_it_goes_online() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        let running = |plugins: &Plugins| {
            let updates = plugins.saved.model_updates;
            (plugins.running(Plugin::ModelIntelligence), updates)
        };
        let switch = "Enable Model Intelligence";
        click(&mut plugins, switch);
        // Nothing happens before the answer, which names the whole address.
        assert!(!plugins.has(Plugin::ModelIntelligence));
        let asked = labels(&mut plugins);
        assert!(asked.contains_key(QUESTION) && asked.contains_key(UPDATES));
        assert!(asked.keys().any(|label| label.contains(ADDRESS)));
        click(&mut plugins, "Cancel");
        assert!(!labels(&mut plugins).contains_key(QUESTION));
        assert!(!plugins.has(Plugin::ModelIntelligence));
        click(&mut plugins, switch);
        click(&mut plugins, "Enable without updates");
        assert_eq!(running(&plugins), (true, false));
        assert!(!plugins.reads_models(Plugin::ModelIntelligence));

        click(&mut plugins, switch);
        assert_eq!(running(&plugins), (false, false));
        // The answer was no, so nobody asks again.
        click(&mut plugins, switch);
        assert!(!labels(&mut plugins).contains_key(QUESTION));
        assert_eq!(running(&plugins), (true, false));

        // Once its data is deleted the question comes back.
        plugins.forget(Plugin::ModelIntelligence);
        assert_eq!(running(&plugins), (false, false));
        click(&mut plugins, switch);
        assert!(labels(&mut plugins).contains_key(QUESTION));
        click(&mut plugins, USAGE);
        assert!(!plugins.saved.model_usage);
        click(&mut plugins, "Allow and enable");
        assert_eq!(running(&plugins), (true, true));
        assert!(plugins.reads_models(Plugin::ModelIntelligence));
        assert!(!plugins.reads_models(Plugin::QuotaAlerts));
        assert!(!labels(&mut plugins).contains_key(QUESTION));
        // The answer stays until it is changed in the settings of the plugin.
        click(&mut plugins, switch);
        assert!(!plugins.reads_models(Plugin::ModelIntelligence));
        click(&mut plugins, switch);
        assert_eq!(running(&plugins), (true, true));
        plugins.open_detail(Plugin::ModelIntelligence);
        click(&mut plugins, UPDATES);
        assert_eq!(running(&plugins), (true, false));
        click(&mut plugins, USAGE);
        assert!(!plugins.reads_models(Plugin::ModelIntelligence));

        plugins.enable_models(true, true);
        plugins.forget(Plugin::ModelIntelligence);
        assert_eq!(running(&plugins), (false, false));
        let saved = Plugins::open(profile.path(), false);
        assert!(saved.valid_settings && !saved.saved.model_updates && !saved.saved.model_usage);
    }

    #[test]
    fn an_answer_from_an_earlier_version_is_not_asked_for_again() {
        for (updates, usage) in [(true, false), (false, true), (false, false)] {
            let profile = tempfile::tempdir().unwrap();
            let mut plugins = Plugins::open(profile.path(), false);
            plugins.enable_models(updates, usage);
            plugins.enable(Plugin::ModelIntelligence, false);
            let mut saved = serde_json::to_value(&plugins.saved).unwrap();
            saved.as_object_mut().unwrap().remove("modelAsked").unwrap();
            std::fs::write(&plugins.settings_path, saved.to_string()).unwrap();

            let plugins = Plugins::open(profile.path(), false);
            assert!(plugins.valid_settings);
            let asks = plugins.asks(Plugin::ModelIntelligence, true);
            assert_eq!(asks, !updates && !usage);
        }
    }

    #[test]
    fn a_running_page_plugin_adds_its_page_and_leaves_quota_alerts_alone() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::QuotaAlerts, true);
        let alerts = plugins.saved.quota_revision;
        plugins.enable_models(false, false);
        let page = [DashboardPage::ModelIntelligence];
        assert_eq!(plugins.dashboard_pages(), page);

        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::ModelIntelligence, false);
        assert_eq!(plugins.dashboard_pages(), []);
        plugins.enable(Plugin::ModelIntelligence, true);
        assert_eq!(plugins.saved.quota_revision, alerts);
        plugins.enable_all(false);
        assert_eq!(plugins.dashboard_pages(), []);
        plugins.enable_all(true);
        // Pausing concerns every plugin. The other changes keep the readings of Quota alerts.
        assert_ne!(plugins.saved.quota_revision, alerts);
        let alerts = plugins.saved.quota_revision;
        plugins.forget(Plugin::ModelIntelligence);
        assert_eq!(plugins.dashboard_pages(), []);
        assert!(plugins.running(Plugin::QuotaAlerts));
        assert_eq!(plugins.saved.quota_revision, alerts);
    }

    #[test]
    fn openai_credits_only_come_with_their_plugin_and_go_with_it() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::OpenAiCredits, true);
        assert_eq!(plugins.credits(), Some(false));
        plugins.edit(|saved| saved.credits_as_balance = true);
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.credits(), Some(true));
        plugins.open_detail(Plugin::OpenAiCredits);
        let shown = labels(&mut plugins);
        assert!(shown.contains_key("Balance only") && !shown.contains_key("Low-quota alerts"));

        // Off keeps the session and the choice. Only deleting the data forgets them.
        plugins.enable(Plugin::OpenAiCredits, false);
        assert!(plugins.credits().is_none() && !plugins.take_forgotten_session());
        plugins.enable(Plugin::OpenAiCredits, true);
        assert_eq!(plugins.credits(), Some(true));
        plugins.forget(Plugin::OpenAiCredits);
        assert!(plugins.take_forgotten_session() && !plugins.take_forgotten_session());
        assert!(plugins.credits().is_none() && !plugins.saved.credits_as_balance);
    }

    #[test]
    fn the_alert_titles_follow_the_language() {
        for word in [
            "{provider}: quota low",
            "{provider}: quota recovered",
            "{provider}: quota full",
        ] {
            assert_ne!(Language::Korean.phrase(word), word);
        }
    }
}
