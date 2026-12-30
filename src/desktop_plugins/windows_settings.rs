//! Settings → Plugins on Windows.

use super::model_intelligence::ADDRESS;
use super::{PageAction, Plugin, Plugins, Preferences};
use crate::desktop_locale::{Language, fill, phrase};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::rows::{self, Side, card, note, rule, switch_row};
use crate::desktop_look::{Look, icons, paint};
use crate::plugin_package::Report;
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{
    self, Align, Button, Color32, ColorImage, Key, Layout, Rect, RichText, Role, Sense, Stroke,
    TextStyle, TextureHandle, TextureOptions, Ui, WidgetInfo, pos2, vec2,
};
use std::cell::OnceCell;
use std::io::Cursor;
use std::sync::Arc;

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
const UPDATES: &str = "Look for newer model scores online";
const QUESTION: &str = "What may Model Intelligence do?";
const USAGE: &str = "Use my totals by model";
const PAGES: usize = 2;
const AUTOMATION: usize = 4;
const LIMITS: usize = 5;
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

    /// Where its type is in [`TYPES`], and the color of that type.
    fn kind(self, dark: bool) -> (usize, Color32) {
        let rgb = Color32::from_rgb;
        match self {
            Self::ModelIntelligence if dark => (PAGES, rgb(188, 165, 216)),
            Self::ModelIntelligence => (PAGES, rgb(115, 86, 135)),
            Self::QuotaAlerts if dark => (AUTOMATION, rgb(139, 202, 185)),
            Self::QuotaAlerts => (AUTOMATION, rgb(34, 107, 92)),
            Self::OpenAiCredits if dark => (LIMITS, rgb(143, 184, 222)),
            Self::OpenAiCredits => (LIMITS, rgb(47, 98, 143)),
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    detail: Option<Plugin>,
    kind: usize,
    /// The open Uninstall panel, and whether it keeps the preferences.
    uninstall: Option<bool>,
    consent: Option<Consent>,
    /// The switch for the usage beside that question.
    usage: bool,
    /// The picture of the package being looked at.
    pub(super) icon: Option<PackagedIcon>,
}

/// Where Model Intelligence asks what it may do.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Consent {
    /// At its switch.
    Enable,
    /// In the review of its package.
    Install,
}

/// The answer about the updates.
enum Answer {
    Cancel,
    /// Enables the plugin with or without the updates.
    Enable(bool),
}

impl Plugins {
    /// The section summary. A badge beside the title says the plugin API may change.
    pub(crate) fn summary(&self, language: Language) -> String {
        let count = self.list().count();
        let on = self.list().filter(|plugin| self.running(*plugin)).count();
        match (count, self.saved.plugins_enabled) {
            (_, false) | (0, _) => language.phrase("Off").to_lowercase(),
            _ => language.fill("{on} of {count} on", &[("on", &on), ("count", &count)]),
        }
    }

    /// The installed plugins.
    fn list(&self) -> impl Iterator<Item = Plugin> {
        let plugins = Plugin::ALL.into_iter();
        plugins.filter(|plugin| self.has(*plugin))
    }

    pub(crate) fn windows_settings(&mut self, ui: &mut Ui) -> Option<PageAction> {
        if self.safe_mode {
            note(ui, "Plugins are off for this launch.");
            return None;
        }
        if std::mem::take(&mut self.focus_settings) {
            self.view.detail = Some(Plugin::QuotaAlerts);
        }
        self.view.detail = self.view.detail.filter(|plugin| self.has(*plugin));
        let action = if let Some(plugin) = self.view.detail {
            self.detail_ui(ui, plugin);
            None
        } else {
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
        self.navigation_ui(ui, Some(&mut action));
        self.package_ui(ui);
        let installed: Vec<_> = self.list().collect();
        if installed.is_empty() {
            if self.valid_settings {
                note(
                    ui,
                    "No plugins found. Choose Install from file to add a supported package.",
                );
                ui.add_space(9.0);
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
        let kind = self.view.kind;
        let mut shown = installed;
        shown.retain(|plugin| [0, plugin.kind(false).0].contains(&kind));
        if shown.is_empty() {
            note(ui, "No matching plugins.");
        }
        for (index, plugin) in shown.into_iter().enumerate() {
            if index > 0 {
                rule(ui);
            }
            ui.push_id(plugin.id(), |ui| self.entry_ui(ui, plugin));
        }
        action
    }

    /// One plugin of the list.
    fn entry_ui(&mut self, ui: &mut Ui, plugin: Plugin) {
        let look = Look::of(ui);
        self.identity_ui(ui, plugin);
        ui.horizontal(|ui| {
            let location = RichText::new(phrase(ui, "1 location"))
                .small()
                .color(look.muted);
            ui.label(location).on_hover_text(phrase(ui, "Settings"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (icon, side) = (icons::CHEVRON_RIGHT, Side::Right);
                let open = rows::text_button(ui, icon, side, "Settings", look.muted);
                if open
                    .on_hover_text(named(ui, "Settings for {name}", plugin))
                    .clicked()
                {
                    self.view.detail = Some(plugin);
                }
            });
        });
        ui.add_space(7.0);
    }

    /// The Installed tab, and the actions for every plugin at its right. Over an open plugin it
    /// has only the tab, which returns to the list.
    fn navigation_ui(&mut self, ui: &mut Ui, action: Option<&mut Option<PageAction>>) {
        let look = Look::of(ui);
        let installed = self.list().count();
        let mut back = false;
        let row = ui.horizontal_wrapped(|ui| {
            let label = format!("{} ({installed})", phrase(ui, "Installed"));
            let tab = ui
                .horizontal(|ui| {
                    ui.label(phrase(ui, "Installed"));
                    note(ui, installed.to_string());
                })
                .response
                .rect;
            let Some(action) = action else {
                let tab = ui.interact(tab, ui.scope_id().with("installed"), Sense::click());
                tab.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                back = tab.clicked();
                return tab.rect;
            };
            let (_, name) = ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover());
            name.widget_info(|| WidgetInfo::labeled(Role::Label, true, &label));
            let count = match installed {
                1 => phrase(ui, "1 plugin").to_owned(),
                count => fill(ui, "{count} plugins", &[("count", &count)]),
            };
            if self.saved.plugins_enabled {
                let (_, status) = ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover());
                status.widget_info(|| WidgetInfo::labeled(Role::Label, true, &count));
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
        if back {
            self.leave_settings();
        }
    }

    /// The picture, name and author of the package being looked at, with what it is for.
    pub(super) fn package_identity(&self, ui: &mut Ui, report: &Report) {
        let plugin = Plugin::ALL
            .into_iter()
            .find(|plugin| plugin.id() == report.id);
        let look = Look::of(ui);
        let art = |ui: &Ui, plate: Rect| match (plugin, &self.view.icon) {
            (Some(plugin), _) => paint_icon(ui, plate, plugin),
            (None, icon) => {
                ui.painter().rect_filled(plate, 8, look.overlay(0.06));
                match icon {
                    Some(icon) => icon.paint(ui, plate.shrink(3.0)),
                    None => paint(ui.painter(), icons::PLUGINS, plate.shrink(6.0), look.text),
                }
            }
        };
        let name = plugin.map_or(report.name.as_str(), |plugin| phrase(ui, plugin.name()));
        identity(ui, art, name, &report.author, |_| {});
        let installed = plugin.filter(|plugin| self.has(*plugin) && self.known(*plugin));
        let installed = installed.map(|plugin| self.installed_version(plugin));
        let installed = installed.filter(|version| *version != report.version);
        let version = match installed {
            Some(installed) => format!("v{installed} → v{}", report.version),
            None => format!("v{}", report.version),
        };
        let about = plugin.map_or(report.description.as_str(), |plugin| {
            phrase(ui, plugin.about())
        });
        about_ui(ui, plugin, about, &version);
    }

    fn identity_ui(&mut self, ui: &mut Ui, plugin: Plugin) {
        let name = phrase(ui, plugin.name());
        let art = |ui: &Ui, plate: Rect| paint_icon(ui, plate, plugin);
        identity(ui, art, name, "Javis603", |ui| {
            let ready = self.saved.plugins_enabled && self.known(plugin);
            ui.add_enabled_ui(ready, |ui| {
                let mut enabled = self.enabled(plugin);
                let label = named(ui, "Enable {name}", plugin);
                if rows::switch(ui, &label, &mut enabled) {
                    self.view.consent = None;
                    if self.asks(plugin, enabled) {
                        self.ask(Consent::Enable);
                    } else {
                        self.enable(plugin, enabled);
                    }
                }
            });
        });
        let known = self.known(plugin);
        let version = known.then(|| format!("v{}", self.installed_version(plugin)));
        let about = phrase(ui, plugin.about());
        about_ui(ui, Some(plugin), about, &version.unwrap_or_default());
        if !self.known(plugin) {
            note(ui, "This version of the plugin isn't supported yet.");
        }
        if plugin == Plugin::ModelIntelligence && self.view.consent == Some(Consent::Enable) {
            ui.add_space(6.0);
            let answer = consent_ui(ui, &mut self.view.usage);
            if let Some(Answer::Enable(updates)) = answer {
                self.enable_models(updates, self.view.usage);
            }
            if answer.is_some() {
                self.view.consent = None;
            }
        }
    }

    /// Whether enabling a plugin needs an answer about what it may do first.
    fn asks(&self, plugin: Plugin, enable: bool) -> bool {
        enable && plugin == Plugin::ModelIntelligence && !self.saved.model_asked
    }

    fn ask(&mut self, consent: Consent) {
        self.view.consent = Some(consent);
        self.view.usage = self.saved.model_usage;
    }

    pub(super) fn close_consent(&mut self) {
        self.view.consent = None;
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
        let mut updates = None;
        let mut update = false;
        let mut close = false;
        card(ui, "Review package", |ui| {
            self.preview_ui(ui);
            let ready = self.supported() && !self.reviewed_installed();
            let newer = self.update_available();
            if !self.supported() {
                ui.label(phrase(ui, self.refusal()));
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
            if self.view.consent == Some(Consent::Install) {
                match consent_ui(ui, &mut self.view.usage) {
                    Some(Answer::Cancel) => self.view.consent = None,
                    Some(Answer::Enable(allowed)) => {
                        install = Some(true);
                        updates = Some(allowed);
                    }
                    None => {}
                }
                return;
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
            let plugin = self.reviewed().map(|(plugin, _)| plugin);
            if install == Some(true) && plugin.is_some_and(|plugin| self.asks(plugin, true)) {
                self.ask(Consent::Install);
                install = None;
            }
        });
        if let Some(enabled) = install {
            let usage = self.view.usage;
            self.add(enabled);
            if let Some(updates) = updates.filter(|_| self.has(Plugin::ModelIntelligence)) {
                self.enable_models(updates, usage);
            }
            close = self.reviewed_installed();
        }
        if update {
            self.update();
            close = !self.update_available();
        }
        if close {
            self.clear_preview();
        }
    }

    fn detail_ui(&mut self, ui: &mut Ui, plugin: Plugin) {
        self.navigation_ui(ui, None);
        let text = Look::of(ui).text;
        let (icon, side) = (icons::CHEVRON_LEFT, Side::Left);
        let back = rows::text_button(ui, icon, side, "Installed plugins", text).clicked();
        rule(ui);
        self.identity_ui(ui, plugin);
        ui.add_space(6.0);
        card(ui, "Plugin settings", |ui| match plugin {
            Plugin::ModelIntelligence => self.models_ui(ui),
            Plugin::QuotaAlerts => self.preferences_ui(ui),
            Plugin::OpenAiCredits => self.credits_ui(ui),
        });
        self.uninstall_ui(ui, plugin);
        if back {
            self.leave_settings();
        }
    }

    /// Leaving the panel saves a valid threshold, like leaving its field.
    pub(super) fn close_detail(&mut self) {
        if self.view.detail == Some(Plugin::QuotaAlerts)
            && let Ok(value) = self.threshold_draft.trim().parse()
            && (1..=99).contains(&value)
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
        if changed {
            self.change_preferences(|preferences| *preferences = next);
        }
        let mut page = self.saved.windows_quota_delivery;
        let mut deliver = self.saved.quota_notifications;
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
            self.edit(|saved| saved.credits_as_balance = only);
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
            self.edit(|saved| saved.model_updates = updates);
        }
        updates_note(ui);
        rule(ui);
        let mut usage = self.saved.model_usage;
        if usage_switch(ui, &mut usage) {
            self.edit(|saved| saved.model_usage = usage);
        }
    }

    fn uninstall_ui(&mut self, ui: &mut Ui, plugin: Plugin) {
        let Some(mut keep) = self.view.uninstall else {
            if ui.button(phrase(ui, "Uninstall")).clicked() {
                self.view.uninstall = Some(true);
            }
            return;
        };
        ui.strong(named(ui, "Uninstall {name}?", plugin));
        ui.checkbox(&mut keep, phrase(ui, "Keep saved plugin data"));
        self.view.uninstall = Some(keep);
        ui.horizontal(|ui| {
            if ui.button(phrase(ui, "Cancel")).clicked() {
                self.view.uninstall = None;
            }
            if ui.button(phrase(ui, "Uninstall")).clicked() {
                self.uninstall(plugin, keep);
            }
        });
    }
}

/// What the switch for newer scores allows.
fn updates_note(ui: &mut Ui) {
    let terms = "While its page is open, the plugin reads newer scores from {address}, at most once an hour. It uses your proxy setting and sends nothing about you or your usage. Without this, the page shows the scores of the package and their date.";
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

/// The picture, name and author of a plugin, with what `end` puts at the right.
fn identity(
    ui: &mut Ui,
    art: impl FnOnce(&Ui, Rect),
    name: &str,
    author: &str,
    end: impl FnOnce(&mut Ui),
) {
    let look = Look::of(ui);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 34.0;
        ui.horizontal(|ui| {
            let (plate, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
            art(ui, plate);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().interact_size.y = 16.0;
                let size = TextStyle::Body.resolve(ui.style()).size * 1.18;
                ui.label(rows::heading(ui, name).size(size));
                ui.horizontal(|ui| {
                    if !author.is_empty() {
                        ui.label(RichText::new(author).small().color(look.muted));
                    }
                    let (local, line) = (phrase(ui, "Local"), look.line(0.18));
                    rows::tag(ui, local, 3, Color32::TRANSPARENT, line, look.muted);
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), end);
        });
    });
    ui.add_space(5.0);
}

/// The version and type of a plugin, over what it is for.
fn about_ui(ui: &mut Ui, plugin: Option<Plugin>, about: &str, version: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if !version.is_empty() {
            note(ui, version);
        }
        if let Some(plugin) = plugin {
            let (kind, color) = plugin.kind(ui.visuals().dark_mode);
            let kind = phrase(ui, TYPES[kind]);
            ui.label(RichText::new(kind).small().color(color));
        }
    });
    if !about.is_empty() {
        ui.label(RichText::new(about).color(Look::of(ui).muted));
    }
}

/// The picture a package brings, which becomes a texture when it is first drawn.
pub(super) struct PackagedIcon {
    image: Arc<ColorImage>,
    texture: OnceCell<TextureHandle>,
}

impl From<ColorImage> for PackagedIcon {
    fn from(image: ColorImage) -> Self {
        Self {
            image: Arc::new(image),
            texture: OnceCell::new(),
        }
    }
}

impl PackagedIcon {
    fn paint(&self, ui: &Ui, area: Rect) {
        let texture = self.texture.get_or_init(|| {
            let (image, options) = (self.image.clone(), TextureOptions::LINEAR);
            ui.ctx().load_texture("plugin-package-icon", image, options)
        });
        let area = Rect::from_center_size(area.center(), {
            let size = texture.resolution_vec2();
            size * (area.width() / size.max_elem())
        });
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter()
            .image(texture.id(), area, whole, Color32::WHITE);
    }
}

/// Reads the picture of a package, with the limits Javis has. Any other kind is left out.
pub(super) fn packaged_icon(url: &str) -> Option<ColorImage> {
    const BYTES: usize = 64 * 1024;
    let encoded = url.strip_prefix("data:image/png;base64,")?;
    let encoded = Some(encoded).filter(|encoded| encoded.len() <= BYTES.div_ceil(3) * 4)?;
    let bytes = Cursor::new(STANDARD.decode(encoded).ok()?);
    let mut reader = image::ImageReader::with_format(bytes, image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(256), Some(256));
    reader.limits(limits);
    // Twice the size it is drawn in.
    let small = reader.decode().ok()?.thumbnail(52, 52).into_rgba8();
    let size = [small.width() as usize, small.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, small.as_raw()))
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
    use crate::desktop_look::rows::drawn;
    use crate::desktop_plugins::model_intelligence::{Reading, tests::wait_for};
    use crate::desktop_plugins::{Checked, DashboardPage, load};
    use crate::plugin_package::{MODEL_INTELLIGENCE, OPENAI_CREDITS, QUOTA_ALERTS};
    use eframe::egui::Context;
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
        assert_eq!(plugins.summary(Language::English), "off");
        plugins.enable_all(false);
        assert_eq!(plugins.summary(Language::English), "off");
        plugins.enable_all(true);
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
        assert_eq!(plugins.summary(Language::English), "1 of 1 on");
        plugins.enable(Plugin::QuotaAlerts, false);
        assert_eq!(plugins.summary(Language::English), "0 of 1 on");

        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.installed() && !plugins.running(Plugin::QuotaAlerts));
        plugins.view.detail = Some(Plugin::QuotaAlerts);
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        let waiting = "Saved preferences take effect when the plugin is enabled.";
        assert!(labels.contains_key(waiting));
        assert!(labels["Enable Quota alerts"] && labels["Low-quota alerts"]);
        assert!(!labels["Use defaults"]);

        plugins.enable(Plugin::QuotaAlerts, true);
        plugins.enable_all(false);
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.summary(Language::English), "off");
        assert!(plugins.enabled(Plugin::QuotaAlerts) && !plugins.running(Plugin::QuotaAlerts));
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        assert!(labels.contains_key("1 plugin · Paused"));
        assert!(!labels["Enable Quota alerts"]);
        assert!(labels["Settings"]);
        plugins.enable_all(true);
        assert!(Plugins::open(profile.path(), false).running(Plugin::QuotaAlerts));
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
            plugins.view.detail = Some(Plugin::QuotaAlerts);
            plugins.view.uninstall = Some(keep);
            let labels = drawn(|ui| {
                plugins.windows_settings(ui);
            });
            assert!(labels.contains_key("Uninstall Quota alerts?"));
            plugins.uninstall(Plugin::QuotaAlerts, keep);
            assert!(!plugins.installed() && plugins.view.uninstall.is_none());
            let saved = load(&plugins.settings_path).unwrap();
            assert_eq!(saved.preferences.threshold, if keep { 22 } else { 10 });
            assert_eq!(history.exists(), keep);
            assert!(others.iter().all(|path| path.exists()));
        }
        // Without an alert so far there is nothing to delete.
        let mut plugins = installed(profile.path());
        plugins.uninstall(Plugin::QuotaAlerts, false);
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
        assert!(labels.contains_key("This version of the plugin isn't supported yet."));
        assert!(!labels["Install only"] && !labels["Install and enable"]);
        plugins.add(true);
        assert!(!plugins.installed());

        plugins.preview.as_mut().unwrap().content_digest = QUOTA_ALERTS[0].digest.into();
        let labels = draw(&mut plugins);
        assert!(labels["Install only"] && labels["Install and enable"]);
        plugins.add(false);
        assert!(plugins.installed() && !plugins.running(Plugin::QuotaAlerts));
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
            "quotaNotifications": true, "pluginsEnabled": true,
        });
        std::fs::write(profile.path().join("plugins.json"), saved.to_string()).unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.running(Plugin::QuotaAlerts) && plugins.saved.quota_notifications);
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
        assert!(plugins.running(Plugin::QuotaAlerts) && plugins.saved.quota_notifications);
        assert_eq!(plugins.saved.preferences.threshold, 22);
        assert!(draw(&mut plugins).contains_key("v0.1.1"));
        // The older package doesn't replace the newer one.
        assert!(!plugins.update_available());
    }

    #[test]
    fn an_unknown_package_only_turns_off_its_own_plugin() {
        let profile = tempfile::tempdir().unwrap();
        let file = profile.path().join("plugins.json");
        let newer = "f".repeat(64);
        let saved = serde_json::json!({
            "version": 1, "revision": 4,
            "quotaAlerts": {"digest": newer, "placement": "settings", "enabled": true},
            "modelIntelligence": {"digest": MODEL_INTELLIGENCE[0].digest, "placement": "dashboardPage", "enabled": true},
            "preferences": {"lowQuota": true, "threshold": 22, "recovery": false},
            "quotaNotifications": true, "pluginsEnabled": true,
        });
        std::fs::write(&file, saved.to_string()).unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        assert!(plugins.settings_error.is_none());
        assert!(plugins.running(Plugin::ModelIntelligence));
        assert!(plugins.installed() && !plugins.running(Plugin::QuotaAlerts));
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        assert!(labels.contains_key("This version of the plugin isn't supported yet."));
        assert!(!labels["Enable Quota alerts"] && labels["Enable Model Intelligence"]);

        // Its switch can't be pressed, and another change keeps what was saved for it.
        plugins.enable(Plugin::QuotaAlerts, false);
        plugins.enable_all(false);
        plugins.enable_all(true);
        let saved = load(&file).unwrap();
        let alerts = saved.quota_alerts.unwrap();
        assert!(alerts.enabled && alerts.digest == newer);
        assert_eq!(saved.preferences.threshold, 22);
        assert!(saved.quota_notifications);

        // The package that this version has takes its place.
        plugins.preview = Some(package("quota-alerts", QUOTA_ALERTS[1].digest));
        assert!(plugins.update_available());
        plugins.update();
        assert!(plugins.running(Plugin::QuotaAlerts));
    }

    #[test]
    fn a_threshold_is_saved_when_the_panel_closes_and_an_invalid_one_is_not() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = installed(profile.path());
        for (draft, saved) in [("35", 35), ("0", 35), ("many", 35)] {
            plugins.view.detail = Some(Plugin::QuotaAlerts);
            plugins.threshold_draft = draft.to_owned();
            plugins.leave_settings();
            assert!(plugins.view.detail.is_none());
            assert_eq!(plugins.threshold_draft, "35");
            let reopened = Plugins::open(profile.path(), false);
            assert_eq!(reopened.saved.preferences.threshold, saved);
        }
    }

    #[test]
    fn a_filter_hides_plugins_of_another_type() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = installed(profile.path());
        plugins.look_at(package("model-intelligence", MODEL_INTELLIGENCE[0].digest).into());
        plugins.add(true);
        plugins.clear_preview();
        for (kind, [alerts, models]) in [
            (0, [true, true]),
            (1, [false, false]),
            (PAGES, [false, true]),
            (AUTOMATION, [true, false]),
        ] {
            plugins.view.kind = kind;
            let labels = drawn(|ui| {
                plugins.windows_settings(ui);
            });
            assert_eq!(labels.contains_key("Enable Quota alerts"), alerts);
            assert_eq!(labels.contains_key("Enable Model Intelligence"), models);
            assert_eq!(labels.contains_key("No matching plugins."), kind == 1);
        }
    }

    /// A generated package that passes for the one with `digest`.
    fn package(id: &str, digest: &str) -> Report {
        let scores = crate::desktop_plugins::model_intelligence::tests::source("2026-12-10");
        let package = serde_json::json!({
            "format": 2,
            "manifest": {
                "tmApi": 1, "id": id, "version": "0.1.0", "name": {"en": "Fixture"},
                "ui": "ui.mjs", "files": ["ui.mjs", "snapshot.mjs"],
            },
            "files": {"ui.mjs": "Ly8gZml4dHVyZQ==", "snapshot.mjs": STANDARD.encode(scores)},
        });
        let mut report = crate::plugin_package::inspect(package.to_string().as_bytes()).unwrap();
        report.content_digest = digest.into();
        report
    }

    #[test]
    fn a_package_file_is_ready_to_install_when_its_review_arrives() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join("fixture.tmplugin");
        let source = crate::desktop_plugins::model_intelligence::tests::source("2026-12-10");
        let package = serde_json::json!({
            "format": 2,
            "manifest": {
                "tmApi": 1, "id": "model-intelligence", "version": "0.1.0",
                "name": {"en": "Fixture"}, "ui": "ui.mjs", "files": ["ui.mjs", "snapshot.mjs"],
            },
            "files": {"ui.mjs": "Ly8gZml4dHVyZQ==", "snapshot.mjs": STANDARD.encode(source)},
        });
        std::fs::write(&path, package.to_string()).unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        let ctx = Context::default();
        plugins.review(path, &ctx);
        wait_for(|| plugins.poll(&ctx).then_some(()));
        // Only the scores themselves came back, not their text.
        assert!(plugins.preview.as_ref().unwrap().model_scores.is_none());
        assert_eq!(plugins.scores.as_ref().unwrap().models.len(), 7);
        plugins.clear_preview();
        assert!(plugins.scores.is_none());
    }

    #[test]
    fn a_review_shows_the_picture_author_and_purpose_and_names_a_plugin_once() {
        let picture = |size| {
            let mut bytes = Cursor::new(Vec::new());
            let picture = image::RgbaImage::from_pixel(size, 40, image::Rgba([90, 20, 40, 255]));
            picture
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            format!("data:image/png;base64,{}", STANDARD.encode(bytes.get_ref()))
        };
        let package = |id: &str, icon: &str| {
            let package = serde_json::json!({
                "format": 2,
                "manifest": {
                    "tmApi": 1, "id": id, "version": "0.2.0", "name": "Fixture",
                    "author": "Some\u{202e}one", "description": {"en": "Counts sheep."},
                    "identityIcon": icon, "ui": "ui.mjs", "files": ["ui.mjs"],
                    "views": [{"id": "one", "surfaces": ["home"]}],
                },
                "files": {"ui.mjs": "Ly8gZml4dHVyZQ=="},
            });
            Checked::from(crate::plugin_package::inspect(package.to_string().as_bytes()).unwrap())
        };
        assert!(package("sheep", &picture(300)).icon.is_none());
        assert!(package("sheep", "https://example.com/a.png").icon.is_none());
        let profile = tempfile::tempdir().unwrap();
        let texts = |id: &str| {
            let mut plugins = Plugins::open(profile.path(), false);
            let checked = package(id, &picture(80));
            assert_eq!(checked.icon.as_ref().unwrap().resolution(), [52, 26]);
            plugins.look_at(checked);
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| plugins.preview_ui(ui));
            output.textures_delta.clear();
            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            let texts = nodes.iter().filter_map(|(_, node)| {
                let place = node.bounds()?;
                Some((place.y0, place.x0, node.value()?.to_owned()))
            });
            let mut texts: Vec<_> = texts.collect();
            texts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            let mut texts: Vec<_> = texts.into_iter().map(|(.., text)| text).collect();
            // A label also has a node for its line of text.
            texts.dedup();
            (texts, plugins.view.icon.unwrap().texture.get().is_some())
        };
        let (shown, drawn) = texts("sheep");
        let card = [
            "Fixture",
            "Local",
            "Someone",
            "v0.2.0",
            "Counts sheep.",
            "Home",
        ];
        assert_eq!((shown, drawn), (card.map(ToOwned::to_owned).to_vec(), true));
        // A plugin the app draws itself keeps the picture, name and text it has in the list.
        let (shown, drawn) = texts("model-intelligence");
        assert!(shown[0] == "Model Intelligence" && !drawn, "{shown:?}");
    }

    #[test]
    fn a_review_and_its_messages_follow_the_language() {
        let words = [
            "Adds to {targets}",
            "Replaces {targets}",
            "Changes the look of {targets}",
            "Has its own settings",
            "Has 1 Limits module",
            "Has {count} Limits modules",
            "Page",
            "Notch",
            "Dashboard card",
            "Dashboard page",
            "{provider}: quota low",
            "{provider}: quota recovered",
            "{provider}: quota full",
        ];
        for word in words {
            assert_ne!(Language::Korean.phrase(word), word);
        }
    }

    #[test]
    fn model_scores_come_from_the_package_and_leave_with_the_plugin() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        let report = package("model-intelligence", MODEL_INTELLIGENCE[0].digest);
        plugins.look_at(report.into());
        let scores = plugins.scores.take();
        plugins.add(true);
        // Without its scores the plugin isn't installed.
        assert!(!plugins.has(Plugin::ModelIntelligence) && plugins.settings_error.is_some());

        plugins.scores = scores;
        plugins.add(true);
        assert!(plugins.settings_error.is_none());
        let ctx = Context::default();
        assert!(plugins.watch_models(false, &ctx).is_none());
        let reading = wait_for(|| plugins.watch_models(true, &ctx));
        let Reading::Ready(status) = reading else {
            panic!("the scores can't be read")
        };
        assert!(status.scores.models.len() == 7 && !status.online);
        plugins.enable(Plugin::ModelIntelligence, false);
        assert!(plugins.watch_models(true, &ctx).is_none());
        // Nothing of a disabled plugin stays in memory.
        assert_eq!(std::sync::Arc::strong_count(&status), 1);
        plugins.uninstall(Plugin::ModelIntelligence, true);
        let file = profile.path().join("model-intelligence-package.json");
        assert!(!file.exists());
    }

    /// Draws the section and clicks a button of it.
    fn click(plugins: &mut Plugins, name: &str) {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut frame = |events| {
            time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(560.0, 1600.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                plugins.windows_settings(ui);
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let mut nodes = tree.nodes.iter();
            nodes.find_map(|(_, node)| {
                let at = node.bounds().filter(|_| node.label() == Some(name))?;
                Some(egui::pos2(
                    (at.x0 + at.x1) as f32 / 2.0,
                    (at.y0 + at.y1) as f32 / 2.0,
                ))
            })
        };
        frame(Vec::new());
        let pos = frame(Vec::new()).unwrap_or_else(|| panic!("{name}"));
        frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }

    #[test]
    fn model_intelligence_asks_before_it_goes_online() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        let labels = |plugins: &mut Plugins| {
            drawn(|ui| {
                plugins.windows_settings(ui);
            })
        };
        let running = |plugins: &Plugins| {
            let updates = plugins.saved.model_updates;
            (plugins.running(Plugin::ModelIntelligence), updates)
        };
        plugins.look_at(package("model-intelligence", MODEL_INTELLIGENCE[0].digest).into());
        click(&mut plugins, "Install and enable");
        // Nothing happens before the answer, which names the whole address.
        assert!(!plugins.has(Plugin::ModelIntelligence));
        let asked = labels(&mut plugins);
        assert!(asked.contains_key(QUESTION) && asked.contains_key(UPDATES));
        assert!(asked.keys().any(|label| label.contains(ADDRESS)));
        click(&mut plugins, "Cancel");
        assert!(plugins.preview.is_some() && !plugins.has(Plugin::ModelIntelligence));
        click(&mut plugins, "Install and enable");
        click(&mut plugins, "Enable without updates");
        assert_eq!(running(&plugins), (true, false));
        assert!(!plugins.reads_models(Plugin::ModelIntelligence));
        assert!(plugins.preview.is_none());

        let switch = "Enable Model Intelligence";
        click(&mut plugins, switch);
        assert_eq!(running(&plugins), (false, false));
        // The answer was no, so nobody asks again.
        click(&mut plugins, switch);
        assert!(!labels(&mut plugins).contains_key(QUESTION));
        assert_eq!(running(&plugins), (true, false));

        // After a new installation the question comes back.
        plugins.uninstall(Plugin::ModelIntelligence, true);
        plugins.look_at(package("model-intelligence", MODEL_INTELLIGENCE[0].digest).into());
        click(&mut plugins, "Install only");
        assert_eq!(running(&plugins), (false, false));
        click(&mut plugins, switch);
        assert!(labels(&mut plugins).contains_key(QUESTION));
        assert_eq!(running(&plugins), (false, false));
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
        plugins.view.detail = Some(Plugin::ModelIntelligence);
        click(&mut plugins, UPDATES);
        assert_eq!(running(&plugins), (true, false));
        click(&mut plugins, USAGE);
        assert!(!plugins.reads_models(Plugin::ModelIntelligence));

        plugins.enable_models(true, true);
        plugins.uninstall(Plugin::ModelIntelligence, true);
        assert_eq!(running(&plugins), (false, false));
        let saved = Plugins::open(profile.path(), false);
        assert!(saved.valid_settings && !saved.saved.model_updates && !saved.saved.model_usage);
    }

    #[test]
    fn an_answer_from_an_earlier_version_is_not_asked_for_again() {
        for (updates, usage) in [(true, false), (false, true), (false, false)] {
            let profile = tempfile::tempdir().unwrap();
            let mut plugins = Plugins::open(profile.path(), false);
            plugins.look_at(package("model-intelligence", MODEL_INTELLIGENCE[0].digest).into());
            plugins.add(true);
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
        let mut plugins = installed(profile.path());
        let alerts = plugins.saved.quota_revision;
        assert_eq!(plugins.dashboard_pages(), []);
        plugins.look_at(package("model-intelligence", MODEL_INTELLIGENCE[0].digest).into());
        plugins.add(true);
        assert_eq!(plugins.summary(Language::English), "2 of 2 on");
        assert_eq!(
            plugins.dashboard_pages(),
            [DashboardPage::ModelIntelligence]
        );

        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::ModelIntelligence, false);
        assert_eq!(plugins.summary(Language::English), "1 of 2 on");
        assert_eq!(plugins.dashboard_pages(), []);
        plugins.enable(Plugin::ModelIntelligence, true);
        plugins.enable_all(false);
        assert_eq!(plugins.dashboard_pages(), []);
        plugins.enable_all(true);
        // Pausing concerns both plugins. The other changes keep the readings of Quota alerts.
        assert_ne!(plugins.saved.quota_revision, alerts);
        let alerts = plugins.saved.quota_revision;
        assert!(alerts.is_some());
        plugins.view.detail = Some(Plugin::ModelIntelligence);
        plugins.view.uninstall = Some(true);
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        assert!(labels.contains_key("Uninstall Model Intelligence?"));
        assert!(!labels.contains_key("Low-quota alerts"));
        plugins.uninstall(Plugin::ModelIntelligence, true);
        assert_eq!(plugins.dashboard_pages(), []);
        assert!(plugins.running(Plugin::QuotaAlerts));
        assert_eq!(plugins.saved.quota_revision, alerts);
    }

    #[test]
    fn openai_credits_only_come_with_their_plugin_and_go_with_it() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.credits(), None);
        plugins.preview = Some(package("openai-api-credit", OPENAI_CREDITS[1].digest));
        plugins.add(false);
        assert_eq!(plugins.credits(), None);
        plugins.enable(Plugin::OpenAiCredits, true);
        assert_eq!(plugins.credits(), Some(false));
        plugins.edit(|saved| saved.credits_as_balance = true);
        let mut plugins = Plugins::open(profile.path(), false);
        assert_eq!(plugins.credits(), Some(true));
        plugins.view.detail = Some(Plugin::OpenAiCredits);
        let labels = drawn(|ui| {
            plugins.windows_settings(ui);
        });
        assert!(labels.contains_key("Balance only") && !labels.contains_key("Low-quota alerts"));

        plugins.uninstall(Plugin::OpenAiCredits, true);
        assert!(plugins.credits().is_none() && !plugins.take_forgotten_session());
        plugins.preview = Some(package("openai-api-credit", OPENAI_CREDITS[1].digest));
        plugins.add(true);
        assert_eq!(plugins.credits(), Some(true));
        plugins.uninstall(Plugin::OpenAiCredits, false);
        assert!(plugins.take_forgotten_session() && !plugins.take_forgotten_session());
        assert!(!plugins.saved.credits_as_balance);
    }

    #[test]
    fn a_package_that_cannot_be_installed_says_why() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        for (id, reason) in [
            (
                "openai-api-credit",
                "This version of the plugin isn't supported yet.",
            ),
            (
                "model-intelligence",
                "This version of the plugin isn't supported yet.",
            ),
            (
                "someone-elses",
                "This plugin brings its own code, which Token Monitor Rust doesn't run.",
            ),
        ] {
            plugins.preview = Some(package(id, "generated"));
            let labels = drawn(|ui| {
                plugins.windows_settings(ui);
            });
            assert!(labels.contains_key(reason), "{id}: {labels:?}");
            assert!(!labels["Install only"] && !labels["Install and enable"]);
            plugins.add(true);
            assert_eq!(plugins.list().count(), 0);
        }
    }
}
