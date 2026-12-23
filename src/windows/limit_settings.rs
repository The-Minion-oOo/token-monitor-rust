//! Which AI tool limits are read, how often, and how they are shown.

use super::limit_checks::burn_rate::BASE;
use super::profile_json::{self, Stored};
use crate::desktop_locale::{self, Language, fill, phrase};
use crate::desktop_look::rows::{card, choices, frame, menu_with, note, switch_row};
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt::Display;
use std::io;
use std::path::Path;
use std::time::Duration;

const FILE_LIMIT: u64 = 4096;
const REFRESH_MINUTES: [u64; 5] = [1, 2, 5, 15, 30];
const DEFAULT_REFRESH_MINUTES: u64 = 5;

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

pub(super) struct Settings {
    saved: Stored<Saved>,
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
        }
    }

    pub(super) fn saved(&self) -> Saved {
        self.saved.value
    }

    /// The two switches follow the saved provider list.
    pub(super) fn set_enabled(&mut self, codex: bool, claude: bool) {
        self.saved.value.codex = codex;
        self.saved.value.claude = claude;
    }

    /// Puts the switches back after the provider list couldn't be saved, and says why.
    pub(super) fn revert(&mut self, codex: bool, claude: bool, message: &'static str) {
        let next = Saved {
            codex,
            claude,
            ..self.saved.value
        };
        self.saved.save(next, load);
        self.set_enabled(codex, claude);
        self.saved.message = Some(message);
    }

    pub(super) fn summary(&self, language: Language) -> String {
        let enabled = usize::from(self.saved.value.codex) + usize::from(self.saved.value.claude);
        let refresh = self.saved.value.refresh_label(language);
        let gaps: [(&str, &dyn Display); 2] = [("enabled", &enabled), ("refresh", &refresh)];
        language.fill("{enabled} enabled · {refresh}", &gaps)
    }

    /// Returns true after a saved change.
    pub(super) fn ui(&mut self, ui: &mut Ui) -> bool {
        let saved = self.saved.value;
        let mut next = saved;
        frame(ui, |ui| {
            for enabled in [true, false] {
                let providers = [("Codex", saved.codex), ("Claude Code", saved.claude)];
                let count = providers.iter().filter(|(_, on)| *on == enabled).count();
                if count == 0 {
                    continue;
                }
                let group = if enabled {
                    "Enabled · {count}"
                } else {
                    "Disabled · {count}"
                };
                note(ui, fill(ui, group, &[("count", &count)]));
                for ((name, on), value) in providers
                    .into_iter()
                    .zip([&mut next.codex, &mut next.claude])
                {
                    if on == enabled {
                        switch_row(ui, name, value);
                    }
                }
            }
        });
        card(ui, "Updates", |ui| {
            let language = desktop_locale::language(ui);
            menu_with(ui, "Refresh", &next.refresh_label(language), |ui| {
                ui.selectable_value(&mut next.adaptive, true, phrase(ui, "Adaptive"));
                for minutes in REFRESH_MINUTES {
                    let selected = !next.adaptive && next.refresh_minutes == minutes;
                    if ui
                        .selectable_label(selected, minutes_label(language, minutes))
                        .clicked()
                    {
                        next.adaptive = false;
                        next.refresh_minutes = minutes;
                    }
                }
            });
            if next.adaptive {
                note(
                    ui,
                    "Adjusts the refresh rate to how fast a quota is being consumed: every 5 minutes normally, as often as every minute when needed.",
                );
            }
        });
        card(ui, "Display", |ui| {
            switch_row(ui, "Show Source", &mut next.show_source);
            switch_row(ui, "Mask account emails", &mut next.mask_emails);
            let bars = [(false, "Remaining"), (true, "Used")];
            choices(ui, "Bars show", &mut next.show_used, &bars);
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

/// An account label, with its email masked when that setting is on.
pub(super) fn account_label<'a>(ctx: &Context, label: &'a str) -> Cow<'a, str> {
    if shared(ctx).mask_emails {
        mask_emails(label).into()
    } else {
        label.into()
    }
}

/// The percentage to show and the word after it.
pub(super) fn shown(used_percent: f64, show_used: bool) -> (f64, &'static str) {
    if show_used {
        (used_percent, "used")
    } else {
        (100.0 - used_percent, "left")
    }
}

/// Keeps the first and last character before each @ and leaves other text as it is.
fn mask_emails(label: &str) -> String {
    let words: Vec<_> = label.split(' ').map(mask_email).collect();
    words.join(" ")
}

fn mask_email(word: &str) -> Cow<'_, str> {
    let Some((local, domain)) = word.rsplit_once('@') else {
        return word.into();
    };
    let mut letters = local.chars();
    let (Some(first), false) = (letters.next(), domain.is_empty()) else {
        return word.into();
    };
    let last = letters.next_back().map(String::from).unwrap_or_default();
    format!("{first}***{last}@{domain}").into()
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::collection_settings::tests::frame as click_frame;
    use super::*;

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

    fn saved(root: &Path) -> Saved {
        Settings::open(root).saved()
    }

    #[test]
    fn defaults_match_the_desktop_app_and_drawing_saves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        assert_eq!(settings.summary(Language::English), "2 enabled · 5 min");
        assert!(!click_frame(None, |ui| settings.ui(ui)));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        let defaults = settings.saved();
        assert!(defaults.codex && defaults.claude && !defaults.adaptive);
        assert!(!defaults.show_source && !defaults.mask_emails && !defaults.show_used);
    }

    #[test]
    fn each_control_changes_one_saved_value() {
        let root = tempfile::tempdir().unwrap();
        let mut expected = Saved::default();
        type Edit = fn(&mut Saved);
        let edits: [(&str, Edit); 5] = [
            ("Claude Code", |saved| saved.claude = false),
            ("Show Source", |saved| saved.show_source = true),
            ("Mask account emails", |saved| saved.mask_emails = true),
            ("Used", |saved| saved.show_used = true),
            ("Claude Code", |saved| saved.claude = true),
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
    fn older_and_edited_files_keep_their_valid_values() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("limits.json");
        std::fs::write(&path, r#"{"claude":false,"refresh_minutes":7}"#).unwrap();
        let settings = Settings::open(root.path());
        assert_eq!(settings.summary(Language::English), "1 enabled · 5 min");
        assert!(!settings.saved().claude);

        std::fs::write(&path, r#"{"adaptive":true,"refresh_minutes":30}"#).unwrap();
        let settings = Settings::open(root.path());
        assert_eq!(settings.summary(Language::English), "2 enabled · Adaptive");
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
            ("a@example.com · Team", "a***@example.com · Team"),
            ("Workspace", "Workspace"),
            ("@example.com", "@example.com"),
            ("name@", "name@"),
            (
                "Team · first.last@example.com · a@example.com",
                "Team · f***t@example.com · a***@example.com",
            ),
            ("Work first.last@example.com", "Work f***t@example.com"),
        ] {
            assert_eq!(mask_emails(label), masked);
        }
        let ctx = Context::default();
        assert_eq!(account_label(&ctx, "a@example.com"), "a@example.com");
        mask(&ctx);
        assert_eq!(account_label(&ctx, "a@example.com"), "a***@example.com");
    }

    #[test]
    fn a_switch_goes_back_when_the_provider_list_cannot_be_saved() {
        use super::super::limit_providers::{CODEX, Providers};
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let start = |found| {
            let mut settings = Settings::open(root.path());
            let providers = Providers::start(root.path(), &mut settings, false, found);
            (settings, providers)
        };
        let switch = |settings: &mut Settings, codex| {
            let next = Saved {
                codex,
                ..settings.saved()
            };
            assert!(settings.saved.save(next, load));
        };
        let (mut settings, mut providers) = start(Some(vec!["codex"]));
        assert!(settings.saved().codex && providers.codex_in_background());
        let list = root.path().join("limit-providers.json");
        let held = std::fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&list);
        switch(&mut settings, false);
        providers.follow(&mut settings);
        // The page shows what the next start will do, and why.
        assert!(settings.saved().codex && providers.enabled(CODEX));
        assert_eq!(settings.saved.message, Some("Could not save the settings."));
        drop(held);
        assert!(load(&root.path().join("limits.json")).unwrap().codex);

        switch(&mut settings, false);
        providers.follow(&mut settings);
        assert!(!settings.saved().codex && settings.saved.message.is_none());
        let (settings, providers) = start(None);
        assert!(!settings.saved().codex && !providers.codex_in_background());

        // A list that can't be read or written at start is named there too.
        std::fs::write(&list, "{").unwrap();
        assert!(start(None).0.saved.message.is_some());
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        std::fs::create_dir(root.path().join("limit-providers.json")).unwrap();
        let found = Some(vec!["codex"]);
        let providers = Providers::start(root.path(), &mut settings, false, found);
        assert!(settings.saved.message.is_some() && !providers.codex_in_background());
    }
}
