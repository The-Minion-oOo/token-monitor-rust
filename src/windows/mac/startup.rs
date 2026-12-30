//! Starts the app at sign-in, as a login item that System Settings lists too.

use crate::desktop_locale::{self, Text};
use crate::desktop_look::rows::{button_row, note, switch_row};
use eframe::egui::Ui;
use objc2::rc::Retained;
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::path::Path;

/// Whether this runs from an app bundle, which macOS knows by its identifier.
pub(super) fn is_bundled() -> bool {
    let program = std::env::current_exe().ok();
    let contents = program.as_deref().and_then(Path::parent);
    let contents = contents.and_then(Path::parent);
    contents.is_some_and(|contents| contents.join("Info.plist").is_file())
}

/// A program outside of an app bundle can't be a login item.
fn service() -> Option<Retained<SMAppService>> {
    // A bundled program asks about its own bundle, on the main thread.
    is_bundled().then(|| unsafe { SMAppService::mainAppService() })
}

pub(super) struct Settings {
    service: Option<Retained<SMAppService>>,
    status: SMAppServiceStatus,
    failed: bool,
}

impl Settings {
    /// An app with a profile of its own is a check, which changes nothing outside of it.
    pub(super) fn new(_benchmark: bool, isolated_profile: bool) -> Self {
        Self {
            service: (!isolated_profile).then(service).flatten(),
            status: SMAppServiceStatus::NotFound,
            failed: false,
        }
    }

    pub(super) fn refresh(&mut self) {
        if let Some(service) = &self.service {
            self.status = unsafe { service.status() };
        }
    }

    /// Whether this copy starts at sign-in. `None` where that can't be changed.
    pub(super) fn enabled(&self) -> Option<bool> {
        match self.status {
            SMAppServiceStatus::Enabled | SMAppServiceStatus::RequiresApproval => Some(true),
            SMAppServiceStatus::NotRegistered => Some(false),
            _ => None,
        }
    }

    /// Returns whether the change is in effect.
    pub(super) fn set(&mut self, enable: bool) -> bool {
        if self.enabled() != Some(!enable) {
            return self.enabled() == Some(enable);
        }
        let Some(service) = &self.service else {
            return false;
        };
        let done = unsafe {
            if enable {
                service.registerAndReturnError()
            } else {
                service.unregisterAndReturnError()
            }
        };
        self.refresh();
        done.is_ok() && self.enabled() == Some(enable)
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
        if self.status == SMAppServiceStatus::RequiresApproval {
            let title = "macOS asks you to allow this under Login Items in System Settings.";
            if button_row(ui, title, "Open System Settings", true).clicked() {
                unsafe { SMAppService::openSystemSettingsLoginItems() };
            }
        } else if state.is_none() {
            note(ui, "Sign-in can't be changed for this copy.");
        }
    }
}
