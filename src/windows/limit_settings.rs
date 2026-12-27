//! Which AI tool limits are read, how often, and how they are shown.

use super::limit_checks::burn_rate::BASE;
use super::profile_json::{self, Stored};
use crate::desktop_locale::{self, Language};
use crate::desktop_look::rows::{card, note, switch_row, undo_choices, undo_menu, undo_switch};
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Display;
use std::io;
use std::path::Path;
use std::time::Duration;

const FILE_LIMIT: u64 = 4096;
const REFRESH_MINUTES: [u64; 5] = [1, 2, 5, 15, 30];
const DEFAULT_REFRESH_MINUTES: u64 = 5;

/// How a card opens the history of a quota.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum QuotaHistory {
    #[default]
    Hover,
    Click,
    Off,
}

impl QuotaHistory {
    pub(super) const ALL: [(Self, &str); 3] = [
        (Self::Hover, "On hover"),
        (Self::Click, "On click"),
        (Self::Off, "Off"),
    ];
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct Saved {
    pub(super) codex: bool,
    pub(super) claude: bool,
    pub(super) adaptive: bool,
    refresh_minutes: u64,
    pub(super) show_source: bool,
    mask_emails: bool,
    pub(super) show_used: bool,
    /// Asks codex-resets.com, so it is off until somebody turns it on.
    reset_forecast: bool,
    /// Estimates the limits of OpenCode Go from its messages on this computer.
    pub(super) opencode_local: bool,
    workbuddy_total: bool,
    /// How the Limits page opens the history of an account.
    pub(super) history: QuotaHistory,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            codex: true,
            claude: true,
            adaptive: false,
            refresh_minutes: DEFAULT_REFRESH_MINUTES,
            show_source: false,
            mask_emails: false,
            show_used: false,
            reset_forecast: false,
            opencode_local: false,
            workbuddy_total: false,
            history: QuotaHistory::default(),
        }
    }
}

impl Saved {
    /// The longest time between two readings.
    pub(super) fn interval(self) -> Duration {
        if self.adaptive {
            BASE
        } else {
            Duration::from_secs(self.refresh_minutes * 60)
        }
    }

    fn refresh_label(self, language: Language) -> String {
        if self.adaptive {
            language.phrase("Adaptive").into()
        } else {
            minutes_label(language, self.refresh_minutes)
        }
    }
}

fn minutes_label(language: Language, minutes: u64) -> String {
    language.fill("{minutes} min", &[("minutes", &minutes)])
}

/// The window each provider's history showed last.
type Shown = BTreeMap<String, String>;

pub(super) struct Settings {
    saved: Stored<Saved>,
    shown: Stored<Shown>,
}

fn load_shown(path: &Path) -> io::Result<Shown> {
    match profile_json::read_limited(path, FILE_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Shown::new()),
        result => result,
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    let mut saved = match profile_json::read_limited::<Saved>(path, FILE_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Saved::default(),
        result => result?,
    };
    if !REFRESH_MINUTES.contains(&saved.refresh_minutes) {
        saved.refresh_minutes = DEFAULT_REFRESH_MINUTES;
    }
    Ok(saved)
}

impl Settings {
    pub(super) fn open(state_root: &Path) -> Self {
        Self {
            saved: Stored::open(state_root.join("limits.json"), load),
            shown: Stored::open(state_root.join("limit-history-windows.json"), load_shown),
        }
    }

    /// Keeps the windows chosen in the history of the Limits page.
    pub(super) fn keep_history_windows(&mut self, ctx: &Context) {
        let chosen = ctx.data(|data| data.get_temp::<Shown>(shared_id()));
        match chosen {
            None => {
                let shown = self.shown.value.clone();
                _ = ctx.data_mut(|data| data.insert_temp(shared_id(), shown));
            }
            Some(chosen) if chosen != self.shown.value && self.shown.message.is_none() => {
                _ = self.shown.save(chosen, load_shown);
            }
            Some(_) => (),
        }
    }

    pub(super) fn saved(&self) -> Saved {
        self.saved.value
    }

    /// The two switches follow the provider list.
    pub(super) fn set_enabled(&mut self, codex: bool, claude: bool) {
        self.saved.value.codex = codex;
        self.saved.value.claude = claude;
    }

    /// The switch that only this provider has. Returns true after a saved change.
    pub(super) fn provider_ui(&mut self, ui: &mut Ui, provider: &str) -> bool {
        let mut next = self.saved.value;
        let (name, on, about) = match provider {
            "codex" => (
                "Reset forecast",
                &mut next.reset_forecast,
                "Shows the codex-resets.com reset forecast below Codex limits. This data is not provided by OpenAI.",
            ),
            "opencode" => (
                "Use local DB fallback",
                &mut next.opencode_local,
                "Uses OpenCode's local database when online quota data is unavailable. Off by default: it only sees this device's records.",
            ),
            "workbuddy" => (
                "Show quota total",
                &mut next.workbuddy_total,
                "Combine quotas only when every account has current, compatible limits. Each account still has its own quota.",
            ),
            _ => return false,
        };
        switch_row(ui, name, on);
        note(ui, about);
        self.saved.save(next, load)
    }

    pub(super) fn summary(&self, language: Language, enabled: usize) -> String {
        let refresh = self.saved.value.refresh_label(language);
        let gaps: [(&str, &dyn Display); 2] = [("enabled", &enabled), ("refresh", &refresh)];
        language.fill("{enabled} enabled · {refresh}", &gaps)
    }

    /// Returns true after a saved change.
    pub(super) fn ui(&mut self, ui: &mut Ui) -> bool {
        let saved = self.saved.value;
        let mut next = saved;
        card(ui, "Updates", |ui| {
            let language = desktop_locale::language(ui);
            let first = Saved::default().refresh_minutes;
            let mut chosen = (!next.adaptive).then_some(next.refresh_minutes);
            let every = REFRESH_MINUTES.map(Some);
            let name = |minutes: Option<u64>| match minutes {
                Some(minutes) => minutes_label(language, minutes),
                None => language.phrase("Adaptive").to_owned(),
            };
            let options = [None].into_iter().chain(every);
            if undo_menu(ui, "Refresh", &mut chosen, options, name, Some(first)) {
                next.adaptive = chosen.is_none();
                next.refresh_minutes = chosen.unwrap_or(next.refresh_minutes);
            }
            if next.adaptive {
                note(
                    ui,
                    "Adjusts the refresh rate to how fast a quota is being consumed: every 5 minutes normally, as often as every minute when needed.",
                );
            }
        });
        card(ui, "Display", |ui| {
            let first = Saved::default();
            undo_switch(ui, "Show Source", &mut next.show_source, first.show_source);
            switch_row(ui, "Mask account emails", &mut next.mask_emails);
            let bars = [(false, "Remaining"), (true, "Used")];
            let used = &mut next.show_used;
            undo_choices(ui, "Bars show", used, &bars, first.show_used);
            let opens = &QuotaHistory::ALL;
            undo_choices(ui, "History card", &mut next.history, opens, first.history);
        });
        let changed = self.saved.save(next, load);
        if let Some(message) = self.saved.message {
            note(ui, message);
        }
        changed
    }
}

fn shared_id() -> egui::Id {
    egui::Id::unique("limit-settings")
}

/// Shares the saved settings with every view and window.
pub(super) fn share(ctx: &Context, saved: Saved) {
    ctx.data_mut(|data| data.insert_temp(shared_id(), saved));
}

fn shared(ctx: &Context) -> Saved {
    ctx.data(|data| data.get_temp(shared_id()))
        .unwrap_or_default()
}

/// Whether limit bars count what is used instead of what remains.
pub(super) fn show_used(ctx: &Context) -> bool {
    shared(ctx).show_used
}

/// Whether the accounts of WorkBuddy have a total.
pub(super) fn workbuddy_total(ctx: &Context) -> bool {
    shared(ctx).workbuddy_total
}

/// Whether the reset forecast for Codex is on.
pub(super) fn reset_forecast(ctx: &Context) -> bool {
    shared(ctx).reset_forecast
}

/// How the Limits page opens the history of an account.
pub(super) fn history_card(ctx: &Context) -> QuotaHistory {
    shared(ctx).history
}

/// The window the history of a provider showed last.
pub(super) fn history_window(ctx: &Context, provider: &str) -> Option<String> {
    ctx.data(|data| data.get_temp::<Shown>(shared_id()))?
        .remove(provider)
}

pub(super) fn set_history_window(ctx: &Context, provider: &str, window: &str) {
    ctx.data_mut(|data| {
        let shown = data.get_temp_mut_or_default::<Shown>(shared_id());
        shown.insert(provider.to_owned(), window.to_owned());
    });
}

/// Whether a reading names where it comes from.
pub(super) fn show_source(ctx: &Context) -> bool {
    shared(ctx).show_source
}

/// An account label, with its email masked when that setting is on.
pub(super) fn account_label<'a>(ctx: &Context, label: &'a str) -> Cow<'a, str> {
    if masks_emails(ctx) {
        mask_emails(label).into()
    } else {
        label.into()
    }
}

pub(super) fn masks_emails(ctx: &Context) -> bool {
    shared(ctx).mask_emails
}

/// The percentage to show and the word after it.
pub(super) fn shown(used_percent: f64, show_used: bool) -> (f64, &'static str) {
    if show_used {
        (used_percent, "used")
    } else {
        (100.0 - used_percent, "left")
    }
}

/// Keeps the first and last character before each @ and leaves other text as it is. Those would
/// be all of a name with one or two characters.
pub(super) fn mask_emails(label: &str) -> String {
    let words: Vec<_> = label.split(' ').map(mask_email).collect();
    words.join(" ")
}

/// Whether an address in `name` looks like the one in another of `names` once it is masked.
/// The own name is one of them.
pub(super) fn look_alike<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> bool {
    let masked = mask_emails(name).to_lowercase();
    let mut alike = names.filter(|other| mask_emails(other).to_lowercase() == masked);
    name.contains('@') && alike.nth(1).is_some()
}

/// Tells such an account from the others. It stays the same and says nothing about the account.
pub(super) fn account_mark(number: u64) -> String {
    // The profiles of Codex are counted. Any other number is long and random.
    match number {
        ..100 => format!("#{number}"),
        _ => format!("#{:06x}", number >> 40),
    }
}

fn mask_email(word: &str) -> Cow<'_, str> {
    let Some((local, domain)) = word.rsplit_once('@') else {
        return word.into();
    };
    if local.is_empty() || domain.is_empty() {
        return word.into();
    }
    let mut letters = local.chars();
    match (letters.next(), letters.next_back()) {
        (Some(first), Some(last)) if letters.next().is_some() => {
            format!("{first}***{last}@{domain}").into()
        }
        _ => format!("***@{domain}").into(),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::desktop_look::rows::clicked as click_frame;

    pub(in crate::windows) fn mask(ctx: &Context) {
        let mask_emails = true;
        share(
            ctx,
            Saved {
                mask_emails,
                ..Default::default()
            },
        );
    }

    pub(in crate::windows) fn open_history(ctx: &Context, history: QuotaHistory) {
        let saved = shared(ctx);
        share(ctx, Saved { history, ..saved });
    }

    /// Also names the source of each reading.
    pub(in crate::windows) fn name_sources(ctx: &Context) {
        let show_source = true;
        share(
            ctx,
            Saved {
                show_source,
                ..shared(ctx)
            },
        );
    }

    pub(in crate::windows) fn total_workbuddy(ctx: &Context) {
        let workbuddy_total = true;
        share(
            ctx,
            Saved {
                workbuddy_total,
                ..shared(ctx)
            },
        );
    }

    pub(in crate::windows) fn set_forecast(ctx: &Context, reset_forecast: bool) {
        let saved = shared(ctx);
        share(
            ctx,
            Saved {
                reset_forecast,
                ..saved
            },
        );
    }

    fn saved(root: &Path) -> Saved {
        Settings::open(root).saved()
    }

    #[test]
    fn defaults_match_the_desktop_app_and_drawing_saves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        assert_eq!(settings.summary(Language::English, 2), "2 enabled · 5 min");
        assert!(!click_frame(None, |ui| settings.ui(ui)));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        let defaults = settings.saved();
        assert!(defaults.codex && defaults.claude && !defaults.adaptive);
        assert!(!defaults.show_source && !defaults.mask_emails && !defaults.show_used);
        assert!(!defaults.reset_forecast);
    }

    #[test]
    fn each_control_changes_one_saved_value() {
        let root = tempfile::tempdir().unwrap();
        let mut expected = Saved::default();
        type Edit = fn(&mut Saved);
        let edits: [(&str, Edit); 4] = [
            ("Show Source", |saved| saved.show_source = true),
            ("Mask account emails", |saved| saved.mask_emails = true),
            ("Used", |saved| saved.show_used = true),
            ("On click", |saved| saved.history = QuotaHistory::Click),
        ];
        for (control, edit) in edits {
            let mut settings = Settings::open(root.path());
            assert!(
                click_frame(Some(control), |ui| settings.ui(ui)),
                "{control}"
            );
            edit(&mut expected);
            assert_eq!(saved(root.path()), expected, "{control}");
        }
    }

    #[test]
    fn the_option_of_one_provider_is_on_only_after_a_choice() {
        type Read = fn(&Saved) -> bool;
        let options: [(&str, &str, Read); 3] = [
            ("codex", "Reset forecast", |saved| saved.reset_forecast),
            ("opencode", "Use local DB fallback", |saved| {
                saved.opencode_local
            }),
            ("workbuddy", "Show quota total", |saved| {
                saved.workbuddy_total
            }),
        ];
        for (provider, name, read) in options {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("limits.json");
            std::fs::write(&path, r#"{"codex":true,"refresh_minutes":5}"#).unwrap();
            let mut settings = Settings::open(root.path());
            let mut ui = |click| click_frame(click, |ui| settings.provider_ui(ui, provider));
            assert!(!ui(None));
            assert!(ui(Some(name)));
            let on = options.map(|(_, _, read)| read(&saved(root.path())));
            assert_eq!(on.iter().filter(|on| **on).count(), 1);
            assert!(read(&saved(root.path())), "{provider}");
            assert!(!ui(None));
        }
        let mut settings = Settings::open(tempfile::tempdir().unwrap().path());
        assert!(!click_frame(None, |ui| settings.provider_ui(ui, "kimi")));
    }

    #[test]
    fn the_window_chosen_in_a_history_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        let ctx = Context::default();
        settings.keep_history_windows(&ctx);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        set_history_window(&ctx, "claude", "5h");
        settings.keep_history_windows(&ctx);

        let mut settings = Settings::open(root.path());
        let ctx = Context::default();
        settings.keep_history_windows(&ctx);
        assert_eq!(history_window(&ctx, "claude").as_deref(), Some("5h"));
        assert_eq!(history_window(&ctx, "codex"), None);
    }

    #[test]
    fn older_and_edited_files_keep_their_valid_values() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("limits.json");
        std::fs::write(&path, r#"{"claude":false,"refresh_minutes":7}"#).unwrap();
        let settings = Settings::open(root.path());
        assert_eq!(settings.summary(Language::English, 1), "1 enabled · 5 min");
        assert!(!settings.saved().claude);

        std::fs::write(&path, r#"{"adaptive":true,"refresh_minutes":30}"#).unwrap();
        let settings = Settings::open(root.path());
        assert_eq!(
            settings.summary(Language::English, 2),
            "2 enabled · Adaptive"
        );
        assert_eq!(settings.saved().refresh_minutes, 30);
    }

    #[test]
    fn a_damaged_file_is_kept_when_an_edit_replaces_it() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("limits.json"), "{\"claude\":fal").unwrap();
        let mut settings = Settings::open(root.path());
        assert!(click_frame(Some("Show Source"), |ui| settings.ui(ui)));
        assert!(saved(root.path()).show_source);
        let kept = root.path().join("limits.unreadable-1.json");
        assert_eq!(std::fs::read(kept).unwrap(), b"{\"claude\":fal");
    }

    #[test]
    fn a_failed_save_keeps_the_previous_settings() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        std::fs::create_dir(root.path().join("limits.json")).unwrap();
        assert!(!click_frame(Some("Show Source"), |ui| settings.ui(ui)));
        assert!(!settings.saved().show_source);
        assert_eq!(settings.saved.message, Some("Could not save the settings."));
    }

    #[test]
    fn masked_emails_keep_the_domain_and_workspace() {
        for (label, masked) in [
            ("first.last@example.com", "f***t@example.com"),
            ("a@example.com · Team", "***@example.com · Team"),
            ("ab@example.com", "***@example.com"),
            ("abc@example.com", "a***c@example.com"),
            ("Workspace", "Workspace"),
            ("@example.com", "@example.com"),
            ("name@", "name@"),
            (
                "Team · first.last@example.com · a@example.com",
                "Team · f***t@example.com · ***@example.com",
            ),
            ("Work first.last@example.com", "Work f***t@example.com"),
        ] {
            assert_eq!(mask_emails(label), masked);
        }
        let ctx = Context::default();
        assert_eq!(account_label(&ctx, "a@example.com"), "a@example.com");
        mask(&ctx);
        assert_eq!(account_label(&ctx, "a@example.com"), "***@example.com");
    }
}
