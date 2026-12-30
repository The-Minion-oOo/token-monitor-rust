use super::super::limit_settings::{self, account_label};
use super::super::profile_json;
use super::account_switch::{self, Switches};
use super::history::Account;
use crate::desktop_locale::{fill, language, phrase};
use crate::desktop_look::rows;
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf, Prefix};

const MAX_PROFILES: usize = 16;
const UNREADABLE: &str =
    "The saved Codex profiles need to be readable before changes can be saved.";
pub(super) const TAKEN: &str = "The name or folder already belongs to a Codex profile.";
const PROFILE_LIMIT: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::windows) enum Choice {
    #[default]
    Default,
    Saved(usize),
}

/// Stands for the default profile in the lists, where a saved credential has its random id.
const DEFAULT_SLOT: u64 = 1;

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::windows) struct Profile {
    label: String,
    home: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<String>,
    /// Read it beside the active profile. One from an earlier version waits for its switch.
    #[serde(default)]
    beside: bool,
    /// Like [`DEFAULT_SLOT`]. A file without it is from before one could be removed, when the
    /// place said it.
    #[serde(default)]
    slot: u64,
    #[serde(default)]
    app_managed: bool,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Saved {
    profiles: Vec<Profile>,
    active: Choice,
    default_binding: Option<String>,
    default_beside: bool,
    /// Codex was switched to an added account once. From then on the app looks which one it uses.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    switched: bool,
    /// The highest slot so far, so the one of a removed profile isn't given to another.
    last_slot: u64,
}

/// A profile that is read while another one is active.
#[derive(Clone, PartialEq)]
pub(in crate::windows) struct Beside {
    slot: u64,
    pub(super) home: PathBuf,
    /// The folder of Codex, which can have the newer sign-in of the same account.
    pub(super) codex: Option<PathBuf>,
    /// Codex on this computer uses it.
    current: bool,
}

pub(super) struct Profiles {
    pub(super) path: PathBuf,
    default_home: PathBuf,
    pub(super) saved: Saved,
    readable: bool,
    pub intent: Option<Choice>,
    pub preview: Option<(Choice, Account)>,
    pub message: Option<&'static str>,
    draft_label: String,
    draft_path: String,
    pub(super) logins: super::login::Logins,
    pub(super) removals: super::removal::Removals,
    pub(super) switches: Switches,
}

pub(super) enum Action {
    Check(Choice),
    Confirm,
}

pub(in crate::windows) enum BenchmarkCommand {
    Register(Profile),
    Check(Choice),
    Confirm,
    Cancel,
    /// Codex gets the added account of this slot.
    Switch(u64),
}

impl Profile {
    pub(super) fn new(label: String, home: PathBuf) -> Self {
        Self {
            label,
            home,
            binding: None,
            beside: true,
            slot: 0,
            app_managed: false,
        }
    }

    pub(super) fn managed(label: String, home: PathBuf) -> Self {
        Self {
            app_managed: true,
            ..Self::new(label, home)
        }
    }
}

impl Beside {
    pub(in crate::windows) fn slot(&self) -> u64 {
        self.slot
    }

    pub(super) fn is_default(&self) -> bool {
        self.slot == DEFAULT_SLOT
    }

    /// Whether Codex on this computer uses this account.
    pub(in crate::windows) fn is_current(&self) -> bool {
        self.current
    }
}

impl Profiles {
    pub fn open(path: PathBuf, default_home: PathBuf) -> Self {
        let read = match profile_json::read_limited::<Saved>(&path, PROFILE_LIMIT) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
            result => result,
        };
        let saved = read.and_then(|mut saved| {
            if saved.profiles.len() > MAX_PROFILES
                || !valid_binding(saved.default_binding.as_deref())
                || saved.profiles.iter().any(|profile| {
                    !valid_label(&profile.label)
                        || !is_local_drive(&profile.home)
                        || !valid_binding(profile.binding.as_deref())
                })
                || matches!(saved.active, Choice::Saved(index) if saved.profiles.get(index)
                    .is_none_or(|profile| profile.binding.is_none()))
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            for (place, profile) in (DEFAULT_SLOT + 1..).zip(&mut saved.profiles) {
                if profile.slot <= DEFAULT_SLOT {
                    profile.slot = place;
                }
                saved.last_slot = saved.last_slot.max(profile.slot);
            }
            Ok(saved)
        });
        let readable = saved.is_ok();
        let profiles = Self {
            path,
            default_home,
            saved: saved.unwrap_or_default(),
            readable,
            intent: None,
            preview: None,
            message: (!readable).then_some("Could not read the saved Codex profiles."),
            draft_label: String::new(),
            draft_path: String::new(),
            logins: Default::default(),
            removals: Default::default(),
            switches: Default::default(),
        };
        profiles.clean_up_logins();
        profiles
    }

    pub(super) fn count(&self) -> usize {
        self.saved.profiles.len() + 1
    }

    pub fn active(&self) -> Choice {
        self.saved.active
    }

    pub fn readable(&self) -> bool {
        self.readable
    }

    pub fn home(&self, choice: Choice) -> Option<&Path> {
        match choice {
            Choice::Default => Some(&self.default_home),
            Choice::Saved(index) => self
                .saved
                .profiles
                .get(index)
                .map(|profile| profile.home.as_path()),
        }
    }

    pub(super) fn managed_home(&self, choice: Choice) -> Option<&Path> {
        let Choice::Saved(index) = choice else {
            return None;
        };
        let profile = self.saved.profiles.get(index)?;
        profile.app_managed.then_some(profile.home.as_path())
    }

    pub fn binding(&self) -> Option<&str> {
        match self.active() {
            Choice::Default => self.saved.default_binding.as_deref(),
            Choice::Saved(index) => self.saved.profiles.get(index)?.binding.as_deref(),
        }
    }

    pub(super) fn choices(&self) -> impl Iterator<Item = Choice> + use<> {
        std::iter::once(Choice::Default).chain((0..self.saved.profiles.len()).map(Choice::Saved))
    }

    fn is_beside(&self, choice: Choice) -> bool {
        match choice {
            Choice::Default => self.saved.default_beside,
            Choice::Saved(index) => self.saved.profiles[index].beside,
        }
    }

    /// The profiles to read beside the active one. A switched-off one isn't started, and an
    /// account that Codex uses isn't read twice.
    pub fn beside(&self) -> Vec<Beside> {
        let current = self.current();
        let reads = |choice| choice == self.active() || self.is_beside(choice);
        let twice = |slot| current == Some(slot) && reads(Choice::Default);
        self.choices()
            .filter(|&choice| choice != self.active() && self.is_beside(choice))
            .filter(|&choice| !twice(self.slot(choice)))
            .filter_map(|choice| {
                let home = self.home(choice)?.to_owned();
                let slot = self.slot(choice);
                Some(Beside {
                    slot,
                    home,
                    codex: self.codex_of(choice),
                    current: slot == DEFAULT_SLOT || current == Some(slot),
                })
            })
            .collect()
    }

    /// The folder of Codex, for an account that it can be using.
    pub(super) fn codex_of(&self, choice: Choice) -> Option<PathBuf> {
        let added = self.saved.switched && self.managed_home(choice).is_some();
        added.then(|| self.default_home.clone())
    }

    pub(super) fn was_switched(&self) -> bool {
        self.saved.switched
    }

    /// The accounts that were added here, with their folders.
    pub(super) fn added(&self) -> impl Iterator<Item = (u64, &Path)> {
        let added = self.saved.profiles.iter().filter(|own| own.app_managed);
        added.map(|own| (own.slot, own.home.as_path()))
    }

    /// The parts of a switch of Codex to this account: its work, saving it and going back.
    #[allow(clippy::type_complexity)]
    pub(super) fn switch_job(
        &self,
        slot: u64,
    ) -> Option<(
        account_switch::Job,
        impl FnOnce(Option<(PathBuf, String)>) -> Result<Saved, &'static str> + Send + 'static,
        impl FnOnce() + Send + 'static,
    )> {
        let target = self.added().find(|own| own.0 == slot)?.1.to_owned();
        let job = account_switch::Job {
            codex: self.default_home.clone(),
            root: self.login_root(),
            target,
            added: self.added().map(|(_, home)| home.to_owned()).collect(),
        };
        let names = self.choices().map(|choice| self.label(choice).to_owned());
        let names: Vec<_> = names.collect();
        let (path, before) = (self.path.clone(), self.saved.clone());
        let default_home = self.default_home.clone();
        let mut candidate = before.clone();
        let save = move |kept: Option<(PathBuf, String)>| {
            if let Some((home, email)) = kept {
                if candidate.profiles.len() >= MAX_PROFILES {
                    return Err("You can save up to 16 extra Codex profiles.");
                }
                let free = |name: &str| {
                    valid_label(name) && !names.iter().any(|own| own.eq_ignore_ascii_case(name))
                };
                candidate.add(account_switch::kept(home, email, free), &default_home)?;
            }
            candidate.switched = true;
            // It named the account that Codex had.
            candidate.default_binding = None;
            profile_json::write(&path, &candidate)
                .map_err(|_| "Could not save the Codex profiles.")?;
            Ok(candidate)
        };
        let path = self.path.clone();
        Some((job, save, move || _ = profile_json::write(&path, &before)))
    }

    pub(super) fn slot(&self, choice: Choice) -> u64 {
        match choice {
            Choice::Default => DEFAULT_SLOT,
            Choice::Saved(index) => self.saved.profiles[index].slot,
        }
    }

    pub fn active_slot(&self) -> u64 {
        self.slot(self.active())
    }

    /// The name the user gave the profile of a slot. The default profile has the one of the
    /// account that Codex was switched to.
    pub fn name(&self, slot: u64) -> Option<&str> {
        let slot = match self.current() {
            Some(current) if slot == DEFAULT_SLOT => current,
            _ => slot,
        };
        let saved = |choice: &Choice| self.slot(*choice) == slot && *choice != Choice::Default;
        self.choices().find(saved).map(|choice| self.label(choice))
    }

    pub(super) fn set_beside(&mut self, choice: Choice, on: bool) -> Result<(), &'static str> {
        let mut candidate = self.saved.clone();
        candidate.set_beside(choice, on);
        self.save(candidate)
    }

    pub(super) fn label(&self, choice: Choice) -> &str {
        match choice {
            Choice::Default => "Default Codex profile",
            Choice::Saved(index) => &self.saved.profiles[index].label,
        }
    }

    /// The label as the page shows it. A saved name stays as it was typed.
    pub(super) fn shown(&self, ui: &Ui, choice: Choice) -> String {
        let label = match choice {
            Choice::Default => phrase(ui, self.label(choice)),
            Choice::Saved(_) => self.label(choice),
        };
        let shown = account_label(ui.ctx(), label);
        let names = self.choices().map(|choice| self.label(choice));
        if limit_settings::masks_emails(ui.ctx()) && limit_settings::look_alike(label, names) {
            return format!(
                "{shown} · {}",
                limit_settings::account_mark(self.slot(choice))
            );
        }
        shown.into_owned()
    }

    pub fn select(&mut self, choice: Choice) {
        if self.home(choice).is_some() {
            self.intent = Some(choice);
            self.preview = None;
            self.message = None;
        }
    }

    pub fn cancel(&mut self) {
        self.intent = None;
        self.preview = None;
    }

    fn save(&mut self, candidate: Saved) -> Result<(), &'static str> {
        if !self.readable {
            return Err(UNREADABLE);
        }
        profile_json::write(&self.path, &candidate)
            .map_err(|_| "Could not save the Codex profiles.")?;
        self.saved = candidate;
        Ok(())
    }

    /// Whether one more profile can have this name.
    pub(super) fn check(&self, label: &str) -> Result<(), &'static str> {
        if !self.readable {
            return Err(UNREADABLE);
        }
        if !valid_label(label) {
            return Err("Use a profile name from 1 to 64 characters.");
        }
        let mut names = self.choices().map(|choice| self.label(choice));
        if names.any(|name| name.eq_ignore_ascii_case(label)) {
            return Err(TAKEN);
        }
        if self.saved.profiles.len() >= MAX_PROFILES {
            return Err("You can save up to 16 extra Codex profiles.");
        }
        Ok(())
    }

    pub fn add(&mut self, profile: Profile) -> Result<(), &'static str> {
        self.check(profile.label.trim())?;
        let mut candidate = self.saved.clone();
        candidate.add(profile, &self.default_home)?;
        self.save(candidate)
    }

    pub(super) fn save_login(
        &self,
    ) -> impl FnOnce(Profile) -> Result<Saved, &'static str> + Send + 'static {
        let path = self.path.clone();
        let default_home = self.default_home.clone();
        let mut candidate = self.saved.clone();
        move |profile| {
            candidate.add(profile, &default_home)?;
            profile_json::write(&path, &candidate)
                .map_err(|_| "Could not save the Codex profiles.")?;
            Ok(candidate)
        }
    }

    /// Takes a profile that isn't the active one out of the list.
    pub(super) fn forget(&mut self, choice: Choice) -> Result<(), &'static str> {
        let Choice::Saved(index) = choice else {
            return Ok(());
        };
        let mut candidate = self.saved.clone();
        candidate.profiles.remove(index);
        if let Choice::Saved(active) = &mut candidate.active
            && *active > index
        {
            *active -= 1;
        }
        self.save(candidate)?;
        // They name a profile by its place.
        self.cancel();
        Ok(())
    }

    pub fn activate(&mut self, choice: Choice, account: &Account) -> Result<(), &'static str> {
        let mut candidate = self.saved.clone();
        let binding = Some(account.binding().to_owned());
        match choice {
            Choice::Default => candidate.default_binding = binding,
            Choice::Saved(index) => {
                candidate
                    .profiles
                    .get_mut(index)
                    .ok_or("Could not find that Codex profile.")?
                    .binding = binding;
            }
        }
        // Two profiles that were both shown stay so.
        if choice != self.active() && self.is_beside(choice) {
            candidate.set_beside(self.active(), true);
        }
        candidate.active = choice;
        self.save(candidate)
    }

    pub fn ui(&mut self, ui: &mut Ui, pending: bool, reading: bool) -> Option<Action> {
        let mut action = None;
        let active = self.shown(ui, self.active());
        let pending = pending || self.removing() || self.switching();
        let can_edit = !pending && !self.signing_in();
        let title = fill(ui, "Codex accounts · {active}", &[("active", &active)]);
        egui::CollapsingHeader::new(title)
            .id_salt("codex-accounts")
            .show(ui, |ui| {
                ui.add_enabled_ui(can_edit, |ui| {
                    let mut selected = None;
                    egui::ComboBox::from_label(phrase(ui, "Limits profile"))
                        .selected_text(active)
                        .show_ui(ui, |ui| {
                            for choice in self.choices() {
                                let label = self.shown(ui, choice);
                                if ui
                                    .selectable_label(choice == self.active(), label)
                                    .clicked()
                                {
                                    selected = Some(choice);
                                }
                            }
                        });
                    if let Some(choice) = selected {
                        self.select(choice);
                    }
                    if let Some((choice, account)) = &self.preview {
                        let own = |name| account_label(ui.ctx(), name).into_owned();
                        let name = account.preview_name.as_deref();
                        let name = name.map_or_else(|| account.label(language(ui)), own);
                        let profile = self.shown(ui, *choice);
                        ui.label(fill(
                            ui,
                            "Use {name} for {profile}?",
                            &[("name", &name), ("profile", &profile)],
                        ));
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !reading,
                                    egui::Button::new(phrase(ui, "Confirm switch")),
                                )
                                .clicked()
                            {
                                action = Some(Action::Confirm);
                            }
                            if ui.button(phrase(ui, "Cancel")).clicked() {
                                self.cancel();
                            }
                        });
                    } else if let Some(choice) = self.intent {
                        let profile = self.shown(ui, choice);
                        ui.label(fill(
                            ui,
                            "Check and use {profile} for Codex limits?",
                            &[("profile", &profile)],
                        ));
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !reading,
                                    egui::Button::new(phrase(ui, "Check profile")),
                                )
                                .clicked()
                            {
                                self.intent = None;
                                action = Some(Action::Check(choice));
                            }
                            if ui.button(phrase(ui, "Cancel")).clicked() {
                                self.intent = None;
                            }
                        });
                    }
                    let active = self.active();
                    self.switch_ui(ui, active);
                    for choice in self.choices().filter(|&choice| choice != active) {
                        let profile = self.shown(ui, choice);
                        let label = fill(ui, "Also show {profile}", &[("profile", &profile)]);
                        let mut on = self.is_beside(choice);
                        if rows::switch_row(ui, &label, &mut on) {
                            self.message = self.set_beside(choice, on).err();
                        }
                        self.switch_ui(ui, choice);
                        self.removal_ui(ui, choice);
                    }
                });
                ui.add_enabled_ui(!pending, |ui| self.login_ui(ui));
                ui.add_enabled_ui(can_edit, |ui| {
                    ui.collapsing(phrase(ui, "Add an existing Codex profile"), |ui| {
                        let label = ui.label(phrase(ui, "Profile name"));
                        ui.add(egui::TextEdit::singleline(&mut self.draft_label).char_limit(64))
                            .labelled_by(label.id);
                        let label = ui.label(phrase(ui, "Full Codex profile folder path"));
                        ui.add(egui::TextEdit::singleline(&mut self.draft_path).char_limit(4096))
                            .labelled_by(label.id);
                        if ui.button(phrase(ui, "Save profile")).clicked() {
                            let home = self.draft_path.trim().into();
                            let profile = Profile::new(self.draft_label.clone(), home);
                            self.message = match self.add(profile) {
                                Ok(()) => {
                                    self.draft_label.clear();
                                    self.draft_path.clear();
                                    Some("Saved the Codex profile.")
                                }
                                Err(message) => Some(message),
                            };
                        }
                    });
                });
                if self.switching() {
                    ui.label(phrase(ui, "Switching…"));
                } else if pending && !self.removing() {
                    ui.label(phrase(ui, "Checking the selected Codex profile…"));
                } else if pending {
                    ui.label(phrase(ui, "Removing the Codex account…"));
                }
                if let Some(message) = self.message {
                    ui.small(phrase(ui, message));
                }
            });
        action
    }
}

impl Saved {
    fn add(&mut self, profile: Profile, default_home: &Path) -> Result<(), &'static str> {
        if !profile.home.is_absolute() {
            return Err("Use a full folder path.");
        }
        let home = local_home(&profile.home)?;
        if self
            .profiles
            .iter()
            .any(|other| same_home(&other.home, &home))
            || local_home(default_home).is_ok_and(|default| same_home(&default, &home))
        {
            return Err(TAKEN);
        }
        self.last_slot = self
            .last_slot
            .max(DEFAULT_SLOT)
            .checked_add(1)
            .ok_or("You can save up to 16 extra Codex profiles.")?;
        self.profiles.push(Profile {
            slot: self.last_slot,
            app_managed: profile.app_managed,
            ..Profile::new(profile.label.trim().into(), home)
        });
        Ok(())
    }
    fn set_beside(&mut self, choice: Choice, on: bool) {
        match choice {
            Choice::Default => self.default_beside = on,
            Choice::Saved(index) => self.profiles[index].beside = on,
        }
    }
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.chars().count() <= 64 && !label.chars().any(char::is_control)
}

fn valid_binding(binding: Option<&str>) -> bool {
    binding.is_none_or(|key| key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn is_local_drive(path: &Path) -> bool {
    path.is_absolute()
        && path.as_os_str().as_encoded_bytes().len() <= 4096
        && (cfg!(unix)
            || matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))))
}

pub(super) fn local_home(path: &Path) -> Result<PathBuf, &'static str> {
    if !is_local_drive(path) {
        return Err("Choose a local folder for the Codex profile.");
    }
    let resolved = path
        .canonicalize()
        .map_err(|_| "Choose an existing folder.")?;
    if !resolved.is_dir() {
        return Err("Choose an existing folder.");
    }
    if cfg!(unix) {
        return Ok(resolved);
    }
    match resolved.components().next() {
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)) => Ok(resolved),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_)) => {
            let path = resolved
                .to_str()
                .and_then(|path| path.strip_prefix(r"\\?\"))
                .ok_or("Use a local Codex profile folder with a standard Windows path.")?;
            let regular = PathBuf::from(path);
            if !regular
                .canonicalize()
                .is_ok_and(|canonical| canonical == resolved)
            {
                return Err("Use a local Codex profile folder with a standard Windows path.");
            }
            Ok(regular)
        }
        _ => Err("Choose a local folder for the Codex profile."),
    }
}

fn same_home(left: &Path, right: &Path) -> bool {
    let (one, other) = (left.to_string_lossy(), right.to_string_lossy());
    left == right || !cfg!(target_os = "linux") && one.eq_ignore_ascii_case(&other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::clicked as frame;
    use crate::windows::limit_settings::tests::mask;

    #[test]
    fn profiles_shown_side_by_side_stay_so_after_a_switch() {
        let root = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let home = root.path().join(name);
            std::fs::create_dir(&home).unwrap();
            home
        };
        let (default, path) = (folder("default"), root.path().join("p.json"));
        // A file of an earlier version. Its profile waits for the switch.
        let older = serde_json::json!({"profiles":[{"label":"First", "home":folder("first")}]});
        profile_json::write(&path, &older).unwrap();
        let mut profiles = Profiles::open(path.clone(), default.clone());
        assert!(profiles.beside().is_empty());
        let added = serde_json::json!({"label":"Second", "home":folder("second")});
        profiles
            .add(serde_json::from_value(added).unwrap())
            .unwrap();
        let slots = |profiles: &Profiles| -> Vec<_> {
            let beside = profiles.beside().into_iter();
            beside.map(|own| (own.slot(), own.is_default())).collect()
        };
        assert_eq!(slots(&profiles), [(3, false)]);
        assert_eq!(profiles.name(3), Some("Second"));
        assert_eq!((profiles.name(1), profiles.active_slot()), (None, 1));

        let account = Account::codex("user", "workspace").unwrap();
        profiles.activate(Choice::Saved(1), &account).unwrap();
        assert_eq!(slots(&profiles), [(1, true)]);
        assert_eq!(profiles.active_slot(), 3);
        profiles.set_beside(Choice::Saved(0), true).unwrap();
        let restarted = Profiles::open(path, default);
        assert_eq!(slots(&restarted), [(1, true), (2, false)]);
        // Going to one that wasn't shown leaves the switches as they are.
        profiles.set_beside(Choice::Default, false).unwrap();
        profiles.activate(Choice::Default, &account).unwrap();
        assert_eq!(slots(&profiles), [(2, false), (3, false)]);
    }

    #[test]
    fn an_email_used_as_a_profile_name_is_masked() {
        let root = tempfile::tempdir().unwrap();
        let mut profiles = Profiles::open(root.path().join("p.json"), root.path().into());
        profiles.saved.profiles.push(Profile {
            label: "first.last@example.com".into(),
            home: root.path().into(),
            binding: None,
            beside: false,
            slot: 2,
            app_managed: false,
        });
        profiles.saved.active = Choice::Saved(0);
        frame(Some("Codex accounts · f***t@example.com"), |ui| {
            mask(ui.ctx());
            profiles.ui(ui, false, false);
        });
        frame(Some("Codex accounts · first.last@example.com"), |ui| {
            profiles.ui(ui, false, false);
        });
        // Another address that looks the same behind the mask.
        profiles.saved.profiles.push(Profile {
            slot: 3,
            ..Profile::new("fast@example.com".into(), root.path().into())
        });
        frame(Some("Codex accounts · f***t@example.com · #2"), |ui| {
            mask(ui.ctx());
            profiles.ui(ui, false, false);
        });
    }
}
