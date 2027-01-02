pub(crate) mod model_intelligence;
mod quota_alerts;
mod windows_settings;

pub(crate) use quota_alerts::{
    Alert as QuotaAlert, Kind as QuotaKind, LegacyCodex, Reading as QuotaReading,
};

use crate::desktop_locale::phrase;
use crate::profile_json;
use eframe::egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};

const CONFIG_LIMIT: u64 = 16 * 1024;

/// A plugin of Token Monitor that this app has built in. Each one is off until it is turned on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Plugin {
    ModelIntelligence,
    QuotaAlerts,
    OpenAiCredits,
}

impl Plugin {
    const ALL: [Self; 3] = [
        Self::ModelIntelligence,
        Self::QuotaAlerts,
        Self::OpenAiCredits,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::ModelIntelligence => "model-intelligence",
            Self::QuotaAlerts => "quota-alerts",
            Self::OpenAiCredits => "openai-api-credit",
        }
    }
}

/// A page that a plugin adds to the Dashboard window.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DashboardPage {
    ModelIntelligence,
}

impl DashboardPage {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::ModelIntelligence => "Model Intelligence",
        }
    }
}

/// How long the Limits page shows an alert.
const ALERT_TIME: std::time::Duration = std::time::Duration::from_secs(12);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Preferences {
    low_quota: bool,
    threshold: u8,
    recovery: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            low_quota: false,
            threshold: 10,
            recovery: false,
        }
    }
}

/// What is saved for a plugin once something about it was chosen.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Installation {
    /// Earlier versions installed a plugin from a file. They only read settings that name its
    /// package and place.
    digest: String,
    placement: String,
    #[serde(default = "on")]
    enabled: bool,
}

impl Installation {
    /// A plugin that is off, with the newest package that earlier versions know.
    fn new(plugin: Plugin) -> Self {
        let (digest, placement) = match plugin {
            Plugin::ModelIntelligence => (
                "91889217db1b892324907215a8d35c171d5ca58c8832f9bd0fb133800352aa08",
                "dashboardPage",
            ),
            Plugin::QuotaAlerts => (
                "2d091f5d37c79dccafa1b16c22dba7125a8ccba2dbf3a42c1874a7d781add836",
                "settings",
            ),
            Plugin::OpenAiCredits => (
                "60bd3e1344991421a5f91afb0ba96d9f524bc9aa29c47b7e65fc28637e0ee699",
                "settings",
            ),
        };
        Self {
            digest: digest.into(),
            placement: placement.into(),
            enabled: false,
        }
    }
}

/// Files saved before the enable switches had every plugin on.
fn on() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    version: u8,
    revision: u64,
    quota_alerts: Option<Installation>,
    preferences: Preferences,
    /// The line on the Limits page, only for Codex. An earlier version had just this one.
    #[serde(default)]
    windows_quota_delivery: bool,
    #[serde(default)]
    quota_notifications: bool,
    #[serde(default = "on")]
    plugins_enabled: bool,
    #[serde(default)]
    model_intelligence: Option<Installation>,
    #[serde(default)]
    openai_credits: Option<Installation>,
    /// Whether OpenAI API Credits shows the balance without the share that is left.
    #[serde(default)]
    credits_as_balance: bool,
    /// The revision that last changed Quota alerts, when a later one changed something else.
    #[serde(default)]
    quota_revision: Option<u64>,
    /// Whether Model Intelligence may ask its address for newer scores.
    #[serde(default)]
    model_updates: bool,
    /// Whether Model Intelligence may read what each model used.
    #[serde(default)]
    model_usage: bool,
    /// Whether the question about these two was answered, with any answer.
    #[serde(default)]
    model_asked: bool,
}

impl Saved {
    fn installation(&self, plugin: Plugin) -> Option<&Installation> {
        match plugin {
            Plugin::ModelIntelligence => self.model_intelligence.as_ref(),
            Plugin::QuotaAlerts => self.quota_alerts.as_ref(),
            Plugin::OpenAiCredits => self.openai_credits.as_ref(),
        }
    }

    fn installation_mut(&mut self, plugin: Plugin) -> &mut Option<Installation> {
        match plugin {
            Plugin::ModelIntelligence => &mut self.model_intelligence,
            Plugin::QuotaAlerts => &mut self.quota_alerts,
            Plugin::OpenAiCredits => &mut self.openai_credits,
        }
    }

    /// The part that starts the Quota alerts again when it changes.
    fn quota(&self) -> (&Option<Installation>, Preferences, [bool; 2], bool) {
        let delivery = [self.windows_quota_delivery, self.quota_notifications];
        let installed = &self.quota_alerts;
        (installed, self.preferences, delivery, self.plugins_enabled)
    }
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            version: 1,
            revision: 0,
            quota_alerts: None,
            preferences: Preferences::default(),
            windows_quota_delivery: false,
            quota_notifications: false,
            plugins_enabled: true,
            model_intelligence: None,
            openai_credits: None,
            credits_as_balance: false,
            quota_revision: None,
            model_updates: false,
            model_usage: false,
            model_asked: false,
        }
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    let mut saved: Saved = match profile_json::read_limited(path, CONFIG_LIMIT) {
        Ok(saved) => saved,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Saved::default(),
        Err(error) => return Err(error),
    };
    if saved.version != 1
        || !(1..=99).contains(&saved.preferences.threshold)
        || (saved.quota_notifications || saved.windows_quota_delivery)
            && saved.quota_alerts.is_none()
        || (saved.model_updates || saved.model_usage) && saved.model_intelligence.is_none()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Only an answer turns these on. Earlier versions didn't save that there was one.
    saved.model_asked |= saved.model_updates || saved.model_usage;
    Ok(saved)
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
    /// Opens the settings of Quota alerts.
    Settings,
    /// Returns from them to the list.
    List,
    /// Deletes the saved data of Quota alerts.
    Forget,
    Threshold(u8),
    LowQuota(bool),
    Recovery(bool),
    Delivery(bool),
    Enable(bool),
    EnableAll(bool),
}

impl Command {
    pub(crate) fn parse(line: &str) -> Option<Self> {
        Some(match line {
            "plugin-settings" => Self::Settings,
            "plugin-list" => Self::List,
            "plugin-forget" => Self::Forget,
            "plugin-low-on" => Self::LowQuota(true),
            "plugin-low-off" => Self::LowQuota(false),
            "plugin-recovery-on" => Self::Recovery(true),
            "plugin-recovery-off" => Self::Recovery(false),
            "plugin-delivery-on" => Self::Delivery(true),
            "plugin-delivery-off" => Self::Delivery(false),
            "plugin-enable" => Self::Enable(true),
            "plugin-disable" => Self::Enable(false),
            "plugin-all-on" => Self::EnableAll(true),
            "plugin-all-off" => Self::EnableAll(false),
            other => Self::Threshold(other.strip_prefix("plugin-threshold ")?.parse().ok()?),
        })
    }
}

pub(crate) struct Plugins {
    profile: PathBuf,
    settings_path: PathBuf,
    lock: &'static str,
    benchmark: bool,
    saved: Saved,
    valid_settings: bool,
    settings_error: Option<&'static str>,
    threshold_draft: String,
    settings_drawn: bool,
    quota: quota_alerts::Monitor,
    page_alert: Option<(QuotaAlert, std::time::Instant)>,
    notifies: bool,
    test: bool,
    forget_session: bool,
    models: model_intelligence::Monitor,
    view: windows_settings::View,
    safe_mode: bool,
}

impl Plugins {
    pub(crate) fn open(profile: &Path, benchmark: bool) -> Self {
        let (file, lock) = if benchmark {
            ("plugins-fixture.json", "plugins-fixture.lock")
        } else {
            ("plugins.json", "plugins.lock")
        };
        let settings_path = profile.join(file);
        let result = load(&settings_path);
        let valid_settings = result.is_ok();
        let saved = result.unwrap_or_default();
        let threshold_draft = saved.preferences.threshold.to_string();
        Self {
            profile: profile.to_owned(),
            settings_path,
            lock,
            benchmark,
            saved,
            valid_settings,
            settings_error: (!valid_settings).then_some("Could not read plugin settings."),
            threshold_draft,
            settings_drawn: false,
            quota: quota_alerts::Monitor::new(profile.join(if benchmark {
                "quota-alerts-fixture.json"
            } else {
                "quota-alerts.json"
            })),
            page_alert: None,
            notifies: false,
            test: false,
            forget_session: false,
            models: model_intelligence::Monitor::new(profile),
            view: windows_settings::View::default(),
            safe_mode: false,
        }
    }

    pub(crate) fn open_windows(profile: &Path, benchmark: bool, safe_mode: bool) -> Self {
        let mut plugins = Self::open(profile, benchmark);
        plugins.safe_mode = safe_mode;
        plugins
    }

    /// Whether something is saved for a plugin.
    fn has(&self, plugin: Plugin) -> bool {
        self.valid_settings && self.saved.installation(plugin).is_some()
    }

    fn adopt(&mut self, saved: Saved) {
        if saved.quota() != self.saved.quota() {
            self.quota.stop();
        }
        if saved.preferences.threshold != self.saved.preferences.threshold {
            self.threshold_draft = saved.preferences.threshold.to_string();
        }
        self.saved = saved;
        self.valid_settings = true;
    }

    fn edit(&mut self, change: impl FnOnce(&mut Saved)) -> bool {
        let Ok(_lock) = profile_json::lock_directory(&self.profile, self.lock) else {
            self.settings_error = Some("Plugin settings are in use or unavailable.");
            return false;
        };
        let Ok(current) = load(&self.settings_path) else {
            self.valid_settings = false;
            self.settings_error = Some("Could not read plugin settings.");
            return false;
        };
        if !self.valid_settings || current != self.saved {
            self.adopt(current);
            self.settings_error = Some("Plugin settings changed in another window. Try again.");
            return false;
        }
        let mut next = current;
        change(&mut next);
        if next != self.saved {
            let Some(revision) = next.revision.checked_add(1) else {
                self.settings_error = Some("Plugin settings cannot be revised.");
                return false;
            };
            next.revision = revision;
            next.quota_revision = Some(if next.quota() == self.saved.quota() {
                self.saved.quota_revision.unwrap_or(self.saved.revision)
            } else {
                revision
            });
            if profile_json::write(&self.settings_path, &next).is_err() {
                self.settings_error = Some("Could not save plugin settings.");
                return false;
            }
            self.adopt(next);
        }
        self.settings_error = None;
        true
    }

    fn settings_feedback(&mut self, ui: &mut Ui) {
        if let Some(message) = self.settings_error {
            ui.label(phrase(ui, message));
        }
        if !self.valid_settings && ui.button(phrase(ui, "Reload plugin settings")).clicked() {
            self.reload();
        }
    }

    fn reload(&mut self) {
        if let Ok(settings) = load(&self.settings_path) {
            self.adopt(settings);
            self.settings_error = None;
        } else {
            self.valid_settings = false;
            self.settings_error = Some("Could not read plugin settings.");
        }
    }

    /// Changes something of one plugin. That alone doesn't turn it on.
    fn edit_plugin(&mut self, plugin: Plugin, change: impl FnOnce(&mut Saved)) -> bool {
        self.edit(|saved| {
            saved
                .installation_mut(plugin)
                .get_or_insert_with(|| Installation::new(plugin));
            change(saved);
        })
    }

    fn change_preferences(&mut self, change: impl FnOnce(&mut Preferences)) {
        self.edit_plugin(Plugin::QuotaAlerts, |saved| change(&mut saved.preferences));
    }

    fn enabled(&self, plugin: Plugin) -> bool {
        let installed = self.saved.installation(plugin);
        installed.is_some_and(|installed| installed.enabled)
    }

    fn running(&self, plugin: Plugin) -> bool {
        !self.safe_mode && self.saved.plugins_enabled && self.enabled(plugin)
    }

    /// The pages of the running plugins in the Dashboard window.
    pub(crate) fn dashboard_pages(&self) -> Vec<DashboardPage> {
        let shown = self.valid_settings && self.running(Plugin::ModelIntelligence);
        Vec::from_iter(shown.then_some(DashboardPage::ModelIntelligence))
    }

    /// What the page of Model Intelligence shows while it is `visible`. Its thread ends and
    /// nothing stays in memory after that.
    pub(crate) fn watch_models(
        &mut self,
        visible: bool,
        ctx: &Context,
    ) -> Option<model_intelligence::Reading> {
        if visible && self.running(Plugin::ModelIntelligence) {
            let online = self.saved.model_updates && !self.benchmark;
            self.models.open(online, ctx)
        } else {
            self.models.close();
            None
        }
    }

    fn enable(&mut self, plugin: Plugin, enabled: bool) {
        if self.saved.plugins_enabled {
            self.edit_plugin(plugin, |saved| {
                if let Some(installed) = saved.installation_mut(plugin) {
                    installed.enabled = enabled;
                }
            });
        }
    }

    /// Whether a plugin may read the tokens of each model now.
    pub(crate) fn reads_models(&self, plugin: Plugin) -> bool {
        let allowed = match plugin {
            Plugin::ModelIntelligence => self.saved.model_usage,
            Plugin::QuotaAlerts | Plugin::OpenAiCredits => false,
        };
        allowed && self.running(plugin)
    }

    /// Starts Model Intelligence with the answers to its questions.
    fn enable_models(&mut self, updates: bool, usage: bool) {
        self.edit_plugin(Plugin::ModelIntelligence, |saved| {
            if let Some(installed) = &mut saved.model_intelligence {
                installed.enabled = true;
            }
            saved.model_updates = updates;
            saved.model_usage = usage;
            saved.model_asked = true;
        });
    }

    fn enable_all(&mut self, enabled: bool) {
        self.edit(|saved| saved.plugins_enabled = enabled);
    }

    /// Turns a plugin off and deletes everything that was saved for it.
    fn forget(&mut self, plugin: Plugin) {
        let forgotten = self.has(plugin)
            && self.edit(|saved| {
                *saved.installation_mut(plugin) = None;
                match plugin {
                    Plugin::ModelIntelligence => {
                        saved.model_updates = false;
                        saved.model_usage = false;
                        saved.model_asked = false;
                    }
                    Plugin::QuotaAlerts => {
                        saved.preferences = Preferences::default();
                        saved.quota_notifications = false;
                        saved.windows_quota_delivery = false;
                    }
                    Plugin::OpenAiCredits => saved.credits_as_balance = false,
                }
            });
        if !forgotten {
            return;
        }
        self.view = windows_settings::View::default();
        self.threshold_draft = self.saved.preferences.threshold.to_string();
        match plugin {
            Plugin::ModelIntelligence => {
                if self.models.forget().is_err() {
                    self.settings_error = Some("Could not delete the model scores of the plugin.");
                }
            }
            Plugin::QuotaAlerts => {
                if self.quota.forget().is_err() {
                    self.settings_error = Some("Could not delete the saved alert history.");
                }
            }
            Plugin::OpenAiCredits => self.forget_session = true,
        }
    }

    /// Where the alerts show: on the Limits page and as notifications.
    fn set_delivery(&mut self, page: bool, notifications: bool) {
        self.edit_plugin(Plugin::QuotaAlerts, |saved| {
            saved.windows_quota_delivery = page;
            saved.quota_notifications = notifications;
        });
    }

    /// Whether OpenAI API Credits runs, and then whether it only shows the balance.
    pub(crate) fn credits(&self) -> Option<bool> {
        let runs = self.valid_settings && self.running(Plugin::OpenAiCredits);
        runs.then_some(self.saved.credits_as_balance)
    }

    /// Whether the data of the plugin was deleted since the last call. The session is saved
    /// with the other credentials.
    pub(crate) fn take_forgotten_session(&mut self) -> bool {
        std::mem::take(&mut self.forget_session)
    }

    pub(crate) fn report_error(&mut self, message: &'static str) {
        self.settings_error = Some(message);
    }

    fn chosen(&self, delivery: bool) -> bool {
        self.running(Plugin::QuotaAlerts)
            && delivery
            && (self.saved.preferences.low_quota || self.saved.preferences.recovery)
    }

    /// Whether the readings of the limits are wanted for notifications.
    pub(crate) fn alerts(&self) -> bool {
        self.chosen(self.saved.quota_notifications)
    }

    /// Whether anything looks at the readings now. The Limits page does only while it is `open`.
    pub(crate) fn watches(&self, open: bool) -> bool {
        self.alerts() && self.notifies || self.chosen(self.saved.windows_quota_delivery) && open
    }

    /// The alert of the Limits page, until it was there for a moment.
    pub(crate) fn show_quota_alert(&mut self, ui: &mut Ui) {
        let Some((alert, until)) = &self.page_alert else {
            return;
        };
        let left = until.checked_duration_since(std::time::Instant::now());
        let title = alert.title(crate::desktop_locale::language(ui));
        let dismissed = left.is_none_or(|left| {
            ui.ctx().request_repaint_after(left);
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("{title} · {}", alert.text));
                ui.button(phrase(ui, "Dismiss")).clicked()
            })
            .inner
        });
        if dismissed {
            self.close_quota_alert();
        }
    }

    pub(crate) fn close_quota_alert(&mut self) {
        self.page_alert = None;
    }

    /// The notifications for the readings, or `None` if there is no newer one. Without a yes to
    /// notifications only Codex is looked at, for the Limits page.
    pub(crate) fn observe_quota(
        &mut self,
        mut readings: Vec<QuotaReading>,
        open: bool,
        now: chrono::DateTime<chrono::Utc>,
        legacy_codex: Option<LegacyCodex<'_>>,
    ) -> Option<Vec<QuotaAlert>> {
        let notifies = self.alerts() && self.notifies;
        if !notifies {
            readings.retain(|reading| reading.codex);
        }
        if !self.watches(open) || !self.quota.wants(&readings, now) {
            return None;
        }
        let Ok(_lock) = profile_json::lock_directory(&self.profile, self.lock) else {
            self.quota.pause();
            return None;
        };
        let Ok(current) = load(&self.settings_path) else {
            self.quota.stop();
            self.valid_settings = false;
            self.settings_error = Some("Could not read plugin settings.");
            return None;
        };
        if current != self.saved || !self.valid_settings {
            self.adopt(current);
            self.settings_error = None;
            return None;
        }
        let revision = current.quota_revision.unwrap_or(current.revision);
        let alerts = self
            .quota
            .accept(revision, current.preferences, readings, now, legacy_codex);
        if open && self.chosen(self.saved.windows_quota_delivery) {
            let codex = alerts.iter().rfind(|alert| alert.codex).cloned();
            let until = std::time::Instant::now() + ALERT_TIME;
            self.page_alert = codex.map(|alert| (alert, until)).or(self.page_alert.take());
        }
        Some(if notifies { alerts } else { Vec::new() })
    }

    /// Whether the system shows notifications of the app now.
    pub(crate) fn set_notifies(&mut self, notifies: bool) {
        self.notifies = notifies;
    }

    /// Whether the test notification was asked for since the last call.
    pub(crate) fn take_test(&mut self) -> bool {
        std::mem::take(&mut self.test)
    }

    fn threshold(&mut self, threshold: Option<u8>) {
        if let Some(threshold) = threshold.filter(|value| (1..=99).contains(value)) {
            self.change_preferences(|preferences| preferences.threshold = threshold);
        } else {
            self.settings_error = Some("Enter a whole percentage from 1 to 99.");
        }
        self.threshold_draft = self.saved.preferences.threshold.to_string();
    }

    pub(crate) fn leave_settings(&mut self) {
        self.close_detail();
        self.threshold_draft = self.saved.preferences.threshold.to_string();
        self.settings_drawn = false;
    }

    pub(crate) fn begin_frame(&mut self) {
        self.settings_drawn = false;
    }

    pub(crate) fn command(&mut self, command: Command) {
        if !self.benchmark || !self.settings_drawn {
            return;
        }
        match command {
            Command::Settings => self.open_detail(Plugin::QuotaAlerts),
            Command::List => self.leave_settings(),
            Command::Forget => self.forget(Plugin::QuotaAlerts),
            Command::Threshold(value) => self.threshold(Some(value)),
            Command::LowQuota(value) => {
                self.change_preferences(|preferences| preferences.low_quota = value);
            }
            Command::Recovery(value) => {
                self.change_preferences(|preferences| preferences.recovery = value);
            }
            Command::Delivery(value) => self.set_delivery(false, value),
            Command::Enable(value) => self.enable(Plugin::QuotaAlerts, value),
            Command::EnableAll(value) => self.enable_all(value),
        }
    }

    pub(crate) fn evidence(&self, show_settings: bool) -> Value {
        json!({
            "settingsError": self.settings_error.is_some(),
            "settingsMounted": show_settings && self.settings_drawn,
            "preferences": self.saved.preferences,
            "revision": self.saved.revision,
            "enabled": self.valid_settings && self.enabled(Plugin::QuotaAlerts),
            "dashboardPages": self.dashboard_pages(),
            "pluginsEnabled": self.saved.plugins_enabled,
            "deliveryEnabled": self.saved.quota_notifications,
            "quotaAlerts": self.quota.evidence(),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #[cfg(windows)]
    #[test]
    fn a_safe_launch_disables_running_plugins_without_editing_the_saved_choices() {
        let root = tempfile::tempdir().unwrap();
        let mut regular = Plugins::open(root.path(), false);
        install_models(&mut regular);
        assert!(regular.running(Plugin::ModelIntelligence));
        let saved = std::fs::read(&regular.settings_path).unwrap();
        drop(regular);

        let safe = Plugins::open_windows(root.path(), false, true);
        assert!(safe.enabled(Plugin::ModelIntelligence));
        assert!(!safe.running(Plugin::ModelIntelligence));
        assert!(safe.dashboard_pages().is_empty());
        drop(safe);
        assert_eq!(
            std::fs::read(root.path().join("plugins.json")).unwrap(),
            saved
        );
        assert!(Plugins::open(root.path(), false).running(Plugin::ModelIntelligence));
    }

    use super::*;

    /// Model Intelligence with generated scores, which may read what each model used.
    pub(crate) fn install_models(plugins: &mut Plugins) {
        plugins
            .models
            .replace_packaged(model_intelligence::tests::source("2026-12-10"));
        plugins.enable_models(false, true);
        assert!(plugins.running(Plugin::ModelIntelligence));
    }

    #[test]
    fn a_stale_window_adopts_a_deletion_without_saving_its_edits() {
        let profile = tempfile::tempdir().unwrap();
        let mut current = Plugins::open(profile.path(), false);
        current.enable(Plugin::QuotaAlerts, true);
        current.threshold(Some(22));
        let mut stale = Plugins::open(profile.path(), false);
        current.forget(Plugin::QuotaAlerts);

        stale.change_preferences(|preferences| preferences.recovery = true);
        assert!(!stale.has(Plugin::QuotaAlerts));
        assert!(stale.settings_error.is_some());
        assert_eq!(stale.saved, current.saved);
        assert_eq!(load(&current.settings_path).unwrap(), current.saved);

        stale.enable(Plugin::QuotaAlerts, true);
        assert_eq!(stale.saved.preferences, Preferences::default());
    }

    #[test]
    fn invalid_threshold_restores_draft_before_the_next_edit() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::QuotaAlerts, true);
        plugins.threshold(Some(22));
        let revision = plugins.saved.revision;
        plugins.threshold_draft = "100".into();
        plugins.threshold(Some(100));
        assert_eq!(plugins.threshold_draft, "22");
        assert!(plugins.settings_error.is_some());
        assert_eq!(plugins.saved.revision, revision);

        plugins.change_preferences(|preferences| preferences.low_quota = true);
        assert_eq!(plugins.saved.preferences.threshold, 22);
        assert!(plugins.saved.preferences.low_quota);
        assert!(plugins.settings_error.is_none());
    }

    #[test]
    fn invalid_settings_are_preserved() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::QuotaAlerts, true);
        std::fs::write(&plugins.settings_path, b"{broken").unwrap();

        plugins.forget(Plugin::QuotaAlerts);
        assert!(!plugins.has(Plugin::QuotaAlerts));
        assert!(plugins.settings_error.is_some());
        assert_eq!(std::fs::read(&plugins.settings_path).unwrap(), b"{broken");
        assert!(!Plugins::open(profile.path(), false).running(Plugin::QuotaAlerts));
    }

    #[cfg(windows)]
    #[test]
    fn old_preferences_and_deleted_ones_require_delivery_opt_in() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        plugins.enable(Plugin::QuotaAlerts, true);
        plugins.change_preferences(|preferences| preferences.low_quota = true);
        let mut previous = serde_json::to_value(&plugins.saved).unwrap();
        for field in ["quotaNotifications", "pluginsEnabled"] {
            previous.as_object_mut().unwrap().remove(field).unwrap();
        }
        previous["quotaAlerts"]
            .as_object_mut()
            .unwrap()
            .remove("enabled")
            .unwrap();
        // The Limits page showed the alerts of Codex. That was no yes to notifications, which
        // are for every provider.
        previous["windowsQuotaDelivery"] = true.into();
        profile_json::write(&plugins.settings_path, &previous).unwrap();

        let mut plugins = Plugins::open(profile.path(), false);
        assert!(!plugins.saved.quota_notifications && plugins.saved.windows_quota_delivery);
        assert!(plugins.saved.preferences.low_quota && plugins.running(Plugin::QuotaAlerts));
        plugins.set_notifies(true);
        assert!(!plugins.alerts() && !plugins.watches(false) && plugins.watches(true));
        let now = chrono::Utc::now();
        let low = |name: &str, codex, remaining| QuotaReading {
            window: name.into(),
            account: Some(name.into()),
            name: name.into(),
            text: "Session".into(),
            others: String::new(),
            checked: now,
            reset: Some(now + chrono::TimeDelta::hours(1)),
            remaining,
            codex,
        };
        let other = || low("Grok", false, 2.0);
        assert!(
            plugins
                .observe_quota(vec![other()], true, now, None)
                .is_none()
        );
        let both = vec![low("Codex", true, 3.0), other()];
        assert!(
            plugins
                .observe_quota(both.clone(), false, now, None)
                .is_none()
        );
        let sent = plugins.observe_quota(both, true, now, None);
        assert!(sent.is_some_and(|sent| sent.is_empty()));
        let (alert, _) = plugins.page_alert.clone().unwrap();
        assert_eq!(
            alert.title(crate::desktop_locale::Language::English),
            "Codex: quota low"
        );
        crate::desktop_look::rows::clicked(Some("Dismiss"), |ui| plugins.show_quota_alert(ui));
        assert!(plugins.page_alert.is_none());

        // With notifications too, the other provider is told once.
        plugins.set_delivery(true, true);
        let sent = plugins
            .observe_quota(vec![other()], false, now, None)
            .unwrap();
        assert_eq!((sent.len(), plugins.page_alert.is_some()), (1, false));
        assert!(plugins.saved.quota_notifications);
        plugins.forget(Plugin::QuotaAlerts);
        plugins.enable(Plugin::QuotaAlerts, true);
        assert!(!plugins.saved.quota_notifications && !plugins.saved.windows_quota_delivery);
        assert!(!plugins.saved.preferences.low_quota);
    }
}
