//! Starts the app at sign-in, through an entry in the autostart folder of the desktop.

use crate::desktop_locale::{self, Text};
use crate::desktop_look::rows::{note, switch_row};
use crate::linux::launch::{Entry, State};
use eframe::egui::Ui;

pub(super) struct Settings {
    benchmark: bool,
    isolated_profile: bool,
    entry: Option<Entry>,
    failed: bool,
}

impl Settings {
    pub(super) fn new(benchmark: bool, isolated_profile: bool) -> Self {
        Self {
            benchmark,
            isolated_profile,
            entry: None,
            failed: false,
        }
    }

    pub(super) fn refresh(&mut self) {
        if !self.benchmark && !self.isolated_profile {
            self.entry = crate::linux::sign_in_entry();
        }
    }

    /// Whether this copy starts at sign-in. `None` where that can't be changed.
    pub(super) fn enabled(&self) -> Option<bool> {
        match self.entry.as_ref()?.state {
            State::On | State::EarlierEntry => Some(true),
            State::Off => Some(false),
            State::OtherEntry | State::Unavailable => None,
        }
    }

    /// Returns whether the change is in effect.
    pub(super) fn set(&mut self, enable: bool) -> bool {
        let Some(entry) = &mut self.entry else {
            return false;
        };
        let _ = entry.set(enable);
        self.enabled() == Some(enable)
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        let label = desktop_locale::text(ui, Text::StartAtLogin);
        let state = self.enabled();
        let mut enabled = state == Some(true);
        let mut toggled = false;
        ui.add_enabled_ui(state.is_some(), |ui| {
            toggled = switch_row(ui, label, &mut enabled);
        });
        if toggled {
            self.failed = !self.set(enabled);
        }
        if self.failed {
            note(ui, "Could not change the sign-in entry.");
        }
        let other = self.entry.as_ref().map(|entry| entry.state);
        if other == Some(State::OtherEntry) {
            note(ui, "Another app entry has this name. It stays as it is.");
        } else if state.is_none() {
            note(ui, "Sign-in can't be changed for this copy.");
        }
    }
}
