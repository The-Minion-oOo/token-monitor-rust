#[cfg(windows)]
pub(crate) mod model_intelligence;
mod picker;
#[cfg(windows)]
mod quota_alerts;
#[cfg(windows)]
mod windows_settings;

#[cfg(windows)]
pub(crate) use quota_alerts::{
    Alert as QuotaAlert, Kind as QuotaKind, LegacyCodex, Reading as QuotaReading,
};

use crate::desktop_locale::{Text, fill, phrase, text};
use crate::plugin_package::{
    self, MODEL_INTELLIGENCE, OPENAI_CREDITS, QUOTA_ALERTS, Report, Reviewed, Surface, ViewMode,
};
use crate::profile_json;
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const CONFIG_LIMIT: u64 = 16 * 1024;

/// A plugin with its own version in the app. The code of a package never runs.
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

    fn reviewed(self) -> &'static [Reviewed] {
        match self {
            Self::ModelIntelligence => &MODEL_INTELLIGENCE,
            Self::QuotaAlerts => &QUOTA_ALERTS,
            Self::OpenAiCredits => &OPENAI_CREDITS,
        }
    }

    fn placement(self) -> Surface {
        match self {
            Self::ModelIntelligence => Surface::DashboardPage,
            Self::QuotaAlerts | Self::OpenAiCredits => Surface::Settings,
        }
    }

    /// Where a digest is in the reviewed packages of this plugin.
    fn revision(self, digest: &str) -> Option<usize> {
        let mut reviewed = self.reviewed().iter();
        reviewed.position(|reviewed| reviewed.digest == digest)
    }

    /// Only the Windows app has the Dashboard window and the OpenAI credits so far.
    fn available(self) -> bool {
        cfg!(windows) || self == Self::QuotaAlerts
    }
}

/// A page that a plugin adds to the Dashboard window.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DashboardPage {
    ModelIntelligence,
}

#[cfg(windows)]
impl DashboardPage {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::ModelIntelligence => "Model Intelligence",
        }
    }
}

/// How long the Limits page shows an alert.
#[cfg(windows)]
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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Installation {
    digest: String,
    placement: Surface,
    #[serde(default = "on")]
    enabled: bool,
}

#[cfg(windows)]
impl Installation {
    /// Whether this version of the app has the plugin of the package. A newer version, or a copied
    /// settings file, can name another one. It stays saved, but it doesn't run.
    fn known(&self, plugin: Plugin) -> bool {
        plugin.revision(&self.digest).is_some() && self.placement == plugin.placement()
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
pub(crate) enum PageAction {
    Choose,
    Settings,
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Review,
    Add,
    Settings,
    Remove,
    Threshold(u8),
    LowQuota(bool),
    Recovery(bool),
    #[cfg(windows)]
    Delivery(bool),
    #[cfg(windows)]
    Enable(bool),
    #[cfg(windows)]
    EnableAll(bool),
    /// Returns from the plugin's settings to the installed list.
    #[cfg(windows)]
    List,
}

impl Command {
    pub(crate) fn parse(line: &str) -> Option<Self> {
        Some(match line {
            "plugin-review" => Self::Review,
            "plugin-add" => Self::Add,
            "plugin-settings" => Self::Settings,
            "plugin-remove" => Self::Remove,
            "plugin-low-on" => Self::LowQuota(true),
            "plugin-low-off" => Self::LowQuota(false),
            "plugin-recovery-on" => Self::Recovery(true),
            "plugin-recovery-off" => Self::Recovery(false),
            #[cfg(windows)]
            "plugin-delivery-on" => Self::Delivery(true),
            #[cfg(windows)]
            "plugin-delivery-off" => Self::Delivery(false),
            #[cfg(windows)]
            "plugin-enable" => Self::Enable(true),
            #[cfg(windows)]
            "plugin-disable" => Self::Enable(false),
            #[cfg(windows)]
            "plugin-all-on" => Self::EnableAll(true),
            #[cfg(windows)]
            "plugin-all-off" => Self::EnableAll(false),
            #[cfg(windows)]
            "plugin-list" => Self::List,
            other => Self::Threshold(other.strip_prefix("plugin-threshold ")?.parse().ok()?),
        })
    }

    pub(crate) fn edits_settings(self) -> bool {
        #[cfg(windows)]
        if matches!(
            self,
            Self::Delivery(_) | Self::Enable(_) | Self::EnableAll(_) | Self::List
        ) {
            return true;
        }
        matches!(
            self,
            Self::Threshold(_) | Self::LowQuota(_) | Self::Recovery(_)
        )
    }
}

/// A package that was read, with what its plugin needs. A large one takes a moment, so all of
/// this happens on the thread of the review.
struct Checked {
    report: Report,
    #[cfg(windows)]
    scores: Option<model_intelligence::Scores>,
    #[cfg(windows)]
    icon: Option<eframe::egui::ColorImage>,
}

impl From<Report> for Checked {
    #[cfg(windows)]
    fn from(mut report: Report) -> Self {
        let source = report.model_scores.take();
        let scores = source.and_then(|source| model_intelligence::Scores::packaged(&source));
        let icon = report.icon.take();
        let icon = icon.and_then(|icon| windows_settings::packaged_icon(&icon));
        Self {
            report,
            scores,
            icon,
        }
    }

    #[cfg(not(windows))]
    fn from(report: Report) -> Self {
        Self { report }
    }
}

struct Pending {
    answers: Receiver<io::Result<Checked>>,
    discarded: bool,
    next: Option<PathBuf>,
}

pub(crate) struct Plugins {
    profile: PathBuf,
    settings_path: PathBuf,
    lock: &'static str,
    benchmark: bool,
    saved: Saved,
    valid_settings: bool,
    path_input: String,
    pending: Option<Pending>,
    preview: Option<Report>,
    #[cfg(windows)]
    scores: Option<model_intelligence::Scores>,
    review_error: bool,
    settings_error: Option<&'static str>,
    threshold_draft: String,
    focus_settings: bool,
    settings_drawn: bool,
    #[cfg(windows)]
    quota: quota_alerts::Monitor,
    #[cfg(windows)]
    page_alert: Option<(QuotaAlert, std::time::Instant)>,
    #[cfg(windows)]
    notifies: bool,
    #[cfg(windows)]
    test: bool,
    #[cfg(windows)]
    forget_session: bool,
    #[cfg(windows)]
    models: model_intelligence::Monitor,
    #[cfg(windows)]
    view: windows_settings::View,
    #[cfg(windows)]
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
            path_input: String::new(),
            pending: None,
            preview: None,
            #[cfg(windows)]
            scores: None,
            review_error: false,
            settings_error: (!valid_settings).then_some("Could not read plugin settings."),
            threshold_draft,
            focus_settings: false,
            settings_drawn: false,
            #[cfg(windows)]
            quota: quota_alerts::Monitor::new(profile.join(if benchmark {
                "quota-alerts-fixture.json"
            } else {
                "quota-alerts.json"
            })),
            #[cfg(windows)]
            page_alert: None,
            #[cfg(windows)]
            notifies: false,
            #[cfg(windows)]
            test: false,
            #[cfg(windows)]
            forget_session: false,
            #[cfg(windows)]
            models: model_intelligence::Monitor::new(profile),
            #[cfg(windows)]
            view: windows_settings::View::default(),
            #[cfg(windows)]
            safe_mode: false,
        }
    }

    #[cfg(windows)]
    pub(crate) fn open_windows(profile: &Path, benchmark: bool, safe_mode: bool) -> Self {
        let mut plugins = Self::open(profile, benchmark);
        plugins.safe_mode = safe_mode;
        plugins
    }

    /// Whether Quota alerts is installed.
    pub(crate) fn installed(&self) -> bool {
        self.has(Plugin::QuotaAlerts)
    }

    fn has(&self, plugin: Plugin) -> bool {
        self.valid_settings && self.saved.installation(plugin).is_some()
    }

    fn adopt(&mut self, saved: Saved) {
        #[cfg(windows)]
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

    fn clear_preview(&mut self) {
        self.preview = None;
        self.review_error = false;
        #[cfg(windows)]
        {
            self.scores = None;
            self.view.icon = None;
            self.close_consent();
        }
        if let Some(pending) = &mut self.pending {
            pending.discarded = true;
            pending.next = None;
        }
    }

    pub(crate) fn review(&mut self, path: PathBuf, ctx: &Context) {
        self.path_input = path.to_string_lossy().into_owned();
        self.clear_preview();
        if let Some(pending) = &mut self.pending {
            pending.next = Some(path);
            return;
        }
        let (send, answers) = mpsc::channel();
        let wake = ctx.clone();
        let started = thread::Builder::new()
            .name("plugin-package-review".into())
            .spawn(move || {
                let result = picker::open_package(&path).and_then(plugin_package::inspect);
                let result = result.map(Checked::from);
                if send.send(result).is_ok() {
                    wake.request_repaint_of(eframe::egui::ViewportId::ROOT);
                }
            });
        if started.is_ok() {
            self.pending = Some(Pending {
                answers,
                discarded: false,
                next: None,
            });
        } else {
            self.review_error = true;
        }
    }

    pub(crate) fn poll(&mut self, ctx: &Context) -> bool {
        let Some(pending) = &self.pending else {
            return false;
        };
        let result = match pending.answers.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(io::ErrorKind::Interrupted.into()),
            Ok(result) => result,
        };
        if !pending.discarded {
            self.review_error = result.is_err();
            if let Ok(checked) = result {
                self.look_at(checked);
            }
        }
        if let Some(next) = self.pending.take().and_then(|pending| pending.next) {
            self.review(next, ctx);
        }
        true
    }

    fn look_at(&mut self, checked: Checked) {
        self.preview = Some(checked.report);
        #[cfg(windows)]
        {
            self.scores = checked.scores;
            self.view.icon = checked.icon.map(Into::into);
        }
    }

    /// The plugin and the reviewed revision of the package being looked at.
    fn reviewed(&self) -> Option<(Plugin, &'static Reviewed)> {
        let digest = &self.preview.as_ref()?.content_digest;
        let mut plugins = Plugin::ALL.into_iter().filter(|plugin| plugin.available());
        plugins.find_map(|plugin| {
            let revision = plugin.revision(digest)?;
            Some((plugin, &plugin.reviewed()[revision]))
        })
    }

    fn supported(&self) -> bool {
        self.reviewed().is_some()
    }

    /// Why the package being looked at can't be installed.
    fn refusal(&self) -> &'static str {
        let report = self.preview.as_ref();
        let id = report.map_or("", |report| report.id.as_str());
        match Plugin::ALL.into_iter().find(|plugin| plugin.id() == id) {
            Some(plugin) if !plugin.available() => "This plugin needs the Windows app.",
            Some(_) => "This version of the plugin isn't supported yet.",
            None => "This plugin brings its own code, which Token Monitor Rust doesn't run.",
        }
    }

    /// Whether the plugin of the package being looked at is installed.
    fn reviewed_installed(&self) -> bool {
        self.reviewed().is_some_and(|(plugin, _)| self.has(plugin))
    }

    #[cfg(windows)]
    fn installed_version(&self, plugin: Plugin) -> &'static str {
        let installed = self.saved.installation(plugin);
        installed
            .and_then(|installed| plugin.revision(&installed.digest))
            .map_or("", |revision| plugin.reviewed()[revision].version)
    }

    /// A newer reviewed package of the installed plugin.
    fn update_available(&self) -> bool {
        self.reviewed().is_some_and(|(plugin, package)| {
            self.has(plugin)
                && self.saved.installation(plugin).is_some_and(|installed| {
                    plugin.revision(package.digest) > plugin.revision(&installed.digest)
                })
        })
    }

    /// Moves to the chosen package. The switch, the placement and the preferences stay.
    fn update(&mut self) {
        if let Some((plugin, package)) = self.reviewed().filter(|_| self.update_available())
            && self.prepare(plugin)
        {
            self.edit(|saved| {
                if let Some(installed) = saved.installation_mut(plugin) {
                    installed.digest = package.digest.into();
                    installed.placement = plugin.placement();
                }
            });
        }
    }

    /// Saves what the plugin needs from the package being looked at.
    fn prepare(&mut self, plugin: Plugin) -> bool {
        #[cfg(windows)]
        if plugin == Plugin::ModelIntelligence && self.models.install(self.scores.as_ref()).is_err()
        {
            self.settings_error = Some("Could not save the model scores of the plugin.");
            return false;
        }
        #[cfg(not(windows))]
        let _ = plugin;
        true
    }

    fn add(&mut self, enabled: bool) {
        if let Some((plugin, package)) = self.reviewed().filter(|_| !self.reviewed_installed())
            && self.prepare(plugin)
        {
            self.edit(|saved| {
                *saved.installation_mut(plugin) = Some(Installation {
                    digest: package.digest.into(),
                    placement: plugin.placement(),
                    enabled,
                });
            });
        }
    }

    fn remove(&mut self, plugin: Plugin) {
        if self.has(plugin)
            && self.edit(|saved| {
                *saved.installation_mut(plugin) = None;
                match plugin {
                    Plugin::ModelIntelligence => {
                        saved.model_updates = false;
                        saved.model_usage = false;
                        saved.model_asked = false;
                    }
                    Plugin::QuotaAlerts => {
                        saved.quota_notifications = false;
                        saved.windows_quota_delivery = false;
                    }
                    Plugin::OpenAiCredits => {}
                }
            })
        {
            self.leave_settings();
        }
    }

    fn change_preferences(&mut self, change: impl FnOnce(&mut Preferences)) {
        if self.installed() {
            self.edit(|saved| change(&mut saved.preferences));
        }
    }

    #[cfg(windows)]
    fn known(&self, plugin: Plugin) -> bool {
        let installed = self.saved.installation(plugin);
        installed.is_some_and(|installed| installed.known(plugin))
    }

    #[cfg(windows)]
    fn enabled(&self, plugin: Plugin) -> bool {
        let installed = self.saved.installation(plugin);
        installed.is_some_and(|installed| installed.enabled && installed.known(plugin))
    }

    #[cfg(windows)]
    fn running(&self, plugin: Plugin) -> bool {
        !self.safe_mode && self.saved.plugins_enabled && self.enabled(plugin)
    }

    /// The pages of the running plugins in the Dashboard window.
    #[cfg(windows)]
    pub(crate) fn dashboard_pages(&self) -> Vec<DashboardPage> {
        let shown = self.valid_settings && self.running(Plugin::ModelIntelligence);
        Vec::from_iter(shown.then_some(DashboardPage::ModelIntelligence))
    }

    /// What the page of Model Intelligence shows while it is `visible`. Its thread ends and
    /// nothing stays in memory after that.
    #[cfg(windows)]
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

    #[cfg(windows)]
    fn enable(&mut self, plugin: Plugin, enabled: bool) {
        if self.saved.plugins_enabled && self.known(plugin) {
            self.edit(|saved| {
                if let Some(installed) = saved.installation_mut(plugin) {
                    installed.enabled = enabled;
                }
            });
        }
    }

    /// Whether a plugin may read the tokens of each model now.
    #[cfg(windows)]
    pub(crate) fn reads_models(&self, plugin: Plugin) -> bool {
        let allowed = match plugin {
            Plugin::ModelIntelligence => self.saved.model_usage,
            Plugin::QuotaAlerts | Plugin::OpenAiCredits => false,
        };
        allowed && self.running(plugin)
    }

    /// Starts Model Intelligence with the answers to its questions.
    #[cfg(windows)]
    fn enable_models(&mut self, updates: bool, usage: bool) {
        self.edit(|saved| {
            if let Some(installed) = &mut saved.model_intelligence {
                installed.enabled = true;
                saved.model_updates = updates;
                saved.model_usage = usage;
                saved.model_asked = true;
            }
        });
    }

    #[cfg(windows)]
    fn enable_all(&mut self, enabled: bool) {
        self.edit(|saved| saved.plugins_enabled = enabled);
    }

    #[cfg(windows)]
    fn uninstall(&mut self, plugin: Plugin, keep_data: bool) {
        self.remove(plugin);
        if plugin == Plugin::ModelIntelligence
            && !self.has(plugin)
            && self.settings_error.is_none()
            && self.models.uninstall(keep_data).is_err()
        {
            self.settings_error = Some("Could not delete the model scores of the plugin.");
        }
        if !keep_data && plugin == Plugin::OpenAiCredits && !self.has(plugin) {
            self.edit(|saved| saved.credits_as_balance = false);
            self.forget_session = true;
        }
        if !keep_data
            && plugin == Plugin::QuotaAlerts
            && !self.has(plugin)
            && self.settings_error.is_none()
            && self.edit(|saved| saved.preferences = Preferences::default())
            && self.quota.forget().is_err()
        {
            self.settings_error = Some("Could not delete the saved alert history.");
        }
    }

    /// Where the alerts show: on the Limits page and as notifications.
    #[cfg(windows)]
    fn set_delivery(&mut self, page: bool, notifications: bool) {
        if self.installed() {
            self.edit(|saved| {
                saved.windows_quota_delivery = page;
                saved.quota_notifications = notifications;
            });
        }
    }

    /// Whether OpenAI API Credits runs, and then whether it only shows the balance.
    #[cfg(windows)]
    pub(crate) fn credits(&self) -> Option<bool> {
        let runs = self.valid_settings && self.running(Plugin::OpenAiCredits);
        runs.then_some(self.saved.credits_as_balance)
    }

    /// Whether the plugin was uninstalled with its data since the last call. The session is saved
    /// with the other credentials.
    #[cfg(windows)]
    pub(crate) fn take_forgotten_session(&mut self) -> bool {
        std::mem::take(&mut self.forget_session)
    }

    #[cfg(windows)]
    pub(crate) fn report_error(&mut self, message: &'static str) {
        self.settings_error = Some(message);
    }

    #[cfg(windows)]
    fn chosen(&self, delivery: bool) -> bool {
        self.running(Plugin::QuotaAlerts)
            && delivery
            && (self.saved.preferences.low_quota || self.saved.preferences.recovery)
    }

    /// Whether the readings of the limits are wanted for notifications.
    #[cfg(windows)]
    pub(crate) fn alerts(&self) -> bool {
        self.chosen(self.saved.quota_notifications)
    }

    /// Whether anything looks at the readings now. The Limits page does only while it is `open`.
    #[cfg(windows)]
    pub(crate) fn watches(&self, open: bool) -> bool {
        self.alerts() && self.notifies || self.chosen(self.saved.windows_quota_delivery) && open
    }

    /// The alert of the Limits page, until it was there for a moment.
    #[cfg(windows)]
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

    #[cfg(windows)]
    pub(crate) fn close_quota_alert(&mut self) {
        self.page_alert = None;
    }

    /// The notifications for the readings, or `None` if there is no newer one. Without a yes to
    /// notifications only Codex is looked at, for the Limits page.
    #[cfg(windows)]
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
    #[cfg(windows)]
    pub(crate) fn set_notifies(&mut self, notifies: bool) {
        self.notifies = notifies;
    }

    /// Whether the test notification was asked for since the last call.
    #[cfg(windows)]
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
        #[cfg(windows)]
        self.close_detail();
        self.threshold_draft = self.saved.preferences.threshold.to_string();
        self.focus_settings = false;
        self.settings_drawn = false;
    }

    pub(crate) fn begin_frame(&mut self) {
        self.settings_drawn = false;
    }

    fn settings_action(&mut self) -> Option<PageAction> {
        if self.installed() {
            self.focus_settings = true;
            Some(PageAction::Settings)
        } else {
            None
        }
    }

    pub(crate) fn command(&mut self, command: Command, ctx: &Context) -> Option<PageAction> {
        if !self.benchmark || command.edits_settings() && !self.settings_drawn {
            return None;
        }
        match command {
            Command::Review => self.review(self.profile.join("plugin-review.tmplugin"), ctx),
            Command::Add => self.add(true),
            Command::Remove => self.remove(Plugin::QuotaAlerts),
            Command::Settings => return self.settings_action(),
            Command::Threshold(value) if self.installed() => self.threshold(Some(value)),
            Command::LowQuota(value) => {
                self.change_preferences(|preferences| preferences.low_quota = value);
            }
            Command::Recovery(value) => {
                self.change_preferences(|preferences| preferences.recovery = value);
            }
            #[cfg(windows)]
            Command::Delivery(value) => self.set_delivery(false, value),
            #[cfg(windows)]
            Command::Enable(value) => self.enable(Plugin::QuotaAlerts, value),
            #[cfg(windows)]
            Command::EnableAll(value) => self.enable_all(value),
            #[cfg(windows)]
            Command::List => self.leave_settings(),
            _ => {}
        }
        None
    }

    pub(crate) fn page(&mut self, ui: &mut Ui) -> Option<PageAction> {
        let mut action = None;
        let mut path = None;
        ui.heading("Plugins");
        ui.small("Drop a .tmplugin file here or enter its local path.");
        ui.horizontal(|ui| {
            let field = ui
                .add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .desired_width((ui.available_width() - 85.0).max(100.0))
                        .hint_text("Local package path"),
                )
                .accessible_name("Local plugin package path");
            if field.changed() {
                self.clear_preview();
            }
            if ui
                .add_enabled(
                    self.pending.is_none() && !self.path_input.trim().is_empty(),
                    egui::Button::new("Review"),
                )
                .clicked()
            {
                path = Some(PathBuf::from(self.path_input.trim()));
            }
        });
        if cfg!(any(windows, target_os = "macos"))
            && ui
                .add_enabled(self.pending.is_none(), egui::Button::new("Choose package…"))
                .clicked()
        {
            action = Some(PageAction::Choose);
        }
        let dropped = ui.ctx().input(|input| {
            let files = &input.raw.dropped_files;
            (files.len() == 1).then(|| files[0].path().to_owned())
        });
        if let Some(path) = path.or(dropped) {
            self.review(path, ui.ctx());
        }
        if self.pending.is_some() {
            ui.spinner();
        } else if self.review_error {
            ui.label("Could not review the package. Choose a valid local .tmplugin file.");
        }
        egui::ScrollArea::vertical()
            .id_salt("plugin-review")
            .show(ui, |ui| {
                if self.preview.is_some() {
                    ui.separator();
                    self.preview_ui(ui);
                    if self.supported() {
                        if !self.reviewed_installed() && ui.button("Add to Settings").clicked() {
                            self.add(true);
                        } else if self.update_available() && ui.button("Update").clicked() {
                            self.update();
                        }
                    } else {
                        ui.label(self.refusal());
                    }
                }
                if self.installed() {
                    ui.separator();
                    ui.label(egui::RichText::new("Quota alerts · Settings").strong());
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Open Settings").clicked() {
                            action = self.settings_action();
                        }
                        if ui
                            .button("Remove from Settings")
                            .on_hover_text("Keep the saved preferences")
                            .clicked()
                        {
                            self.remove(Plugin::QuotaAlerts);
                        }
                    });
                }
                self.settings_feedback(ui);
            });
        action
    }

    fn preview_ui(&self, ui: &mut Ui) {
        let Some(report) = &self.preview else {
            return;
        };
        #[cfg(windows)]
        self.package_identity(ui, report);
        #[cfg(not(windows))]
        {
            ui.label(egui::RichText::new(format!("{} {}", report.name, report.version)).strong());
            for text in [&report.author, &report.description] {
                if !text.is_empty() {
                    ui.small(text);
                }
            }
        }
        for view in &report.views {
            let surfaces = view
                .surfaces
                .iter()
                .map(|surface| surface_label(ui, *surface))
                .collect::<Vec<_>>();
            if !surfaces.is_empty() {
                let mut text = surfaces.join(", ");
                // The name of the plugin already stands above.
                if view.title != report.name {
                    text = format!("{} · {text}", view.title);
                }
                ui.label(text);
            }
            if !view.targets.is_empty() {
                let mode = match view.mode {
                    ViewMode::Append => "Adds to {targets}",
                    ViewMode::Replace => "Replaces {targets}",
                    ViewMode::Decorate => "Changes the look of {targets}",
                };
                ui.small(fill(ui, mode, &[("targets", &view.targets.join(", "))]));
            }
        }
        if report.host_settings {
            ui.small(phrase(ui, "Has its own settings"));
        }
        match report.limits_modules {
            0 => {}
            1 => {
                ui.small(phrase(ui, "Has 1 Limits module"));
            }
            count => {
                ui.small(fill(ui, "Has {count} Limits modules", &[("count", &count)]));
            }
        }
    }

    #[cfg(not(windows))]
    pub(crate) fn settings(&mut self, ui: &mut Ui) {
        if !self.installed() {
            ui.label("Add a supported package from Plugins.");
            self.settings_feedback(ui);
            return;
        }
        let heading = ui.heading("Quota alerts");
        if std::mem::take(&mut self.focus_settings) {
            heading.scroll_to_me(Some(egui::Align::TOP));
        }
        ui.small("Alert delivery is available in Windows Codex Limits.");
        let saved_threshold = self.saved.preferences.threshold.to_string();
        let save_threshold = ui
            .horizontal(|ui| {
                ui.label("Threshold (%)");
                let field = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.threshold_draft)
                            .desired_width(55.0)
                            .char_limit(8),
                    )
                    .accessible_name("Quota alert threshold");
                let changed = self.threshold_draft != saved_threshold;
                let enter = (field.has_focus() || field.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let save = ui.add_enabled(changed, egui::Button::new("Save threshold"));
                changed && (save.clicked() || enter)
            })
            .inner;
        if save_threshold {
            self.threshold(self.threshold_draft.trim().parse().ok());
            if !self.installed() {
                return;
            }
        }
        let mut low = self.saved.preferences.low_quota;
        if ui.checkbox(&mut low, "Low quota alerts").changed() {
            self.change_preferences(|preferences| preferences.low_quota = low);
        }
        let mut recovery = self.saved.preferences.recovery;
        if ui.checkbox(&mut recovery, "Recovery alerts").changed() {
            self.change_preferences(|preferences| preferences.recovery = recovery);
        }
        self.settings_feedback(ui);
        self.settings_drawn = true;
    }

    pub(crate) fn evidence(&self, show_settings: bool) -> Value {
        let status = json!({
            "package": self.preview.as_ref().map(|report| &report.id),
            "packageVersion": self.preview.as_ref().map(|report| &report.version),
            "contentDigest": self.preview.as_ref().map(|report| &report.content_digest),
            "fileCount": self.preview.as_ref().map(|report| report.files),
            "hostSettings": self.preview.as_ref().map(|report| report.host_settings),
            "limitsModules": self.preview.as_ref().map(|report| report.limits_modules),
            "supported": self.supported(),
            "placements": self.preview.as_ref().map(|report| report.views.iter()
                .flat_map(|view| view.surfaces.iter().copied()).collect::<Vec<_>>()),
            "targetCount": self.preview.as_ref().map(|report| report.views.iter()
                .map(|view| view.targets.len()).sum::<usize>()),
            "pending": self.pending.is_some(),
            "reviewError": self.review_error,
            "settingsError": self.settings_error.is_some(),
            "installed": self.installed(),
            "settingsMounted": show_settings && self.installed() && self.settings_drawn,
            "preferences": self.saved.preferences,
            "revision": self.saved.revision,
        });
        #[cfg(windows)]
        {
            let mut status = status;
            status["enabled"] = json!(self.enabled(Plugin::QuotaAlerts));
            status["dashboardPages"] = json!(self.dashboard_pages());
            status["pluginsEnabled"] = json!(self.saved.plugins_enabled);
            status["deliveryEnabled"] = json!(self.saved.quota_notifications);
            status["quotaAlerts"] = self.quota.evidence();
            status
        }
        #[cfg(not(windows))]
        status
    }
}

fn surface_label(ui: &Ui, surface: Surface) -> &'static str {
    let name = match surface {
        Surface::Home => "Home",
        Surface::Page => "Page",
        Surface::Notch => "Notch",
        Surface::EdgeDock => return text(ui, Text::EdgeDock),
        Surface::Tray => "Tray",
        Surface::Settings => "Settings",
        Surface::Dashboard => "Dashboard card",
        Surface::DashboardPage => "Dashboard page",
    };
    phrase(ui, name)
}

#[cfg(windows)]
pub(crate) use picker::choose as choose_windows;
#[cfg(target_os = "macos")]
pub(crate) use picker::choose as choose_mac;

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

    pub(super) fn install(plugins: &mut Plugins) {
        assert!(plugins.edit(|saved| {
            saved.quota_alerts = Some(Installation {
                digest: QUOTA_ALERTS[0].digest.into(),
                placement: Surface::Settings,
                enabled: true,
            });
        }));
    }

    /// Model Intelligence with generated scores, which may read what each model used.
    #[cfg(windows)]
    pub(crate) fn install_models(plugins: &mut Plugins) {
        let scores = model_intelligence::tests::scores("2026-12-10");
        plugins.models.install(Some(&scores)).unwrap();
        assert!(plugins.edit(|saved| {
            saved.model_usage = true;
            saved.model_intelligence = Some(Installation {
                digest: MODEL_INTELLIGENCE[0].digest.into(),
                placement: Surface::DashboardPage,
                enabled: true,
            });
        }));
    }

    #[test]
    fn a_stale_window_adopts_removal_without_saving_its_edits() {
        let profile = tempfile::tempdir().unwrap();
        let mut current = Plugins::open(profile.path(), false);
        install(&mut current);
        current.threshold(Some(22));
        let mut stale = Plugins::open(profile.path(), false);
        current.remove(Plugin::QuotaAlerts);

        stale.change_preferences(|preferences| preferences.recovery = true);
        assert!(!stale.installed());
        assert!(stale.settings_error.is_some());
        assert_eq!(stale.saved, current.saved);
        stale.change_preferences(|preferences| preferences.low_quota = true);
        assert_eq!(load(&current.settings_path).unwrap(), current.saved);

        install(&mut stale);
        assert_eq!(stale.saved.preferences.threshold, 22);
        assert!(!stale.saved.preferences.low_quota);
        assert!(!stale.saved.preferences.recovery);
    }

    #[test]
    fn invalid_threshold_restores_draft_before_the_next_edit() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        install(&mut plugins);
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
        install(&mut plugins);
        std::fs::write(&plugins.settings_path, b"{broken").unwrap();

        plugins.remove(Plugin::QuotaAlerts);
        assert!(!plugins.installed());
        assert!(plugins.settings_error.is_some());
        assert_eq!(std::fs::read(&plugins.settings_path).unwrap(), b"{broken");
        assert!(!Plugins::open(profile.path(), false).installed());
    }

    #[cfg(windows)]
    #[test]
    fn old_preferences_and_reinstallation_require_delivery_opt_in() {
        let profile = tempfile::tempdir().unwrap();
        let mut plugins = Plugins::open(profile.path(), false);
        install(&mut plugins);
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
        plugins.remove(Plugin::QuotaAlerts);
        install(&mut plugins);
        assert!(!plugins.saved.quota_notifications && !plugins.saved.windows_quota_delivery);
        assert!(plugins.saved.preferences.low_quota);
    }
}
