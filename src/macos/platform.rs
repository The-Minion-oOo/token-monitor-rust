use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSApplicationPresentationOptions, NSFloatingWindowLevel, NSNormalWindowLevel,
    NSScreen, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Serialize;
use std::path::Path;

use super::preferences::WindowMode;

fn window(frame: &eframe::Frame) -> Option<Retained<NSWindow>> {
    let _main_thread = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(handle) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    // The borrowed frame handle supplies a live AppKit view on the main thread.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

pub(super) fn active_screen(frame: &eframe::Frame) -> Option<Retained<NSScreen>> {
    window(frame)
        .and_then(|window| window.screen())
        .or_else(|| MainThreadMarker::new().and_then(NSScreen::mainScreen))
}

pub(super) fn active_app_fullscreen() -> bool {
    MainThreadMarker::new().is_some_and(|mtm| {
        NSApplication::sharedApplication(mtm)
            .currentSystemPresentationOptions()
            .contains(NSApplicationPresentationOptions::FullScreen)
    })
}

pub(super) fn apply_window_mode(frame: &eframe::Frame, mode: WindowMode) -> bool {
    let Some(window) = window(frame) else {
        return false;
    };
    let current_style = window.styleMask();
    if current_style.contains(NSWindowStyleMask::FullScreen) {
        return false;
    }
    let level = match mode {
        WindowMode::Floating => NSFloatingWindowLevel,
        WindowMode::Normal | WindowMode::Desktop => NSNormalWindowLevel,
    };
    let movable = mode != WindowMode::Desktop;
    let mut style = current_style;
    style.set(NSWindowStyleMask::Resizable, movable);
    if current_style != style {
        window.setStyleMask(style);
    }
    if window.isMovable() != movable {
        window.setMovable(movable);
    }
    if window.level() != level {
        window.setLevel(level);
    }
    true
}

#[derive(Serialize)]
pub(super) struct WindowState {
    level: isize,
    movable: bool,
    resizable: bool,
    pub(super) minimized: bool,
    pub(super) visible: bool,
}

pub(super) fn window_state(frame: &eframe::Frame) -> Option<WindowState> {
    let window = window(frame)?;
    Some(WindowState {
        level: window.level(),
        movable: window.isMovable(),
        resizable: window.styleMask().contains(NSWindowStyleMask::Resizable),
        minimized: window.isMiniaturized(),
        visible: window.isVisible(),
    })
}

pub(super) fn set_window_alpha(frame: &eframe::Frame, alpha: f64) -> bool {
    let Some(window) = window(frame) else {
        return false;
    };
    window.setAlphaValue(alpha);
    true
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum LoginStatus {
    Off,
    On,
    NeedsApproval,
    Unavailable,
}

impl LoginStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::On => "On",
            Self::NeedsApproval => "Approval needed in System Settings",
            Self::Unavailable => "Unavailable for this app bundle",
        }
    }

    fn change(self, enabled: bool) -> Option<LoginChange> {
        match (self, enabled) {
            (Self::Off, true) => Some(LoginChange::Register),
            (Self::On | Self::NeedsApproval, false) => Some(LoginChange::Unregister),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoginChange {
    Register,
    Unregister,
}

pub(super) struct LoginItem {
    service: Option<Retained<SMAppService>>,
    can_change: bool,
}

impl LoginItem {
    pub(super) fn open(can_change: bool) -> Self {
        let app = std::env::current_exe().ok().is_some_and(|exe| {
            exe.parent()
                .and_then(Path::parent)
                .is_some_and(|contents| contents.join("Info.plist").is_file())
        });
        // This runs in the app's main thread, with a bundled macOS executable.
        let service = app.then(|| unsafe { SMAppService::mainAppService() });
        Self {
            service,
            can_change,
        }
    }

    pub(super) fn status(&self) -> LoginStatus {
        let Some(service) = &self.service else {
            return LoginStatus::Unavailable;
        };
        // The retained service refers to the main application bundle.
        match unsafe { service.status() } {
            SMAppServiceStatus::NotRegistered => LoginStatus::Off,
            SMAppServiceStatus::Enabled => LoginStatus::On,
            SMAppServiceStatus::RequiresApproval => LoginStatus::NeedsApproval,
            _ => LoginStatus::Unavailable,
        }
    }

    pub(super) fn can_change(&self) -> bool {
        self.can_change && self.status() != LoginStatus::Unavailable
    }

    pub(super) fn set(&self, enabled: bool) -> Result<(), String> {
        let Some(service) = self.service.as_ref().filter(|_| self.can_change()) else {
            return Err("Start at login is unavailable for this profile.".into());
        };
        let Some(change) = self.status().change(enabled) else {
            return Ok(());
        };
        // Only an explicit settings action changes registration for this bundle.
        unsafe {
            match change {
                LoginChange::Register => service.registerAndReturnError(),
                LoginChange::Unregister => service.unregisterAndReturnError(),
            }
        }
        .map_err(|error| error.localizedDescription().to_string())
    }

    pub(super) fn system_settings(&self) {
        if self.can_change() {
            // Called from a Settings button on the main thread.
            unsafe { SMAppService::openSystemSettingsLoginItems() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LoginChange, LoginStatus};

    #[test]
    fn login_registration_follows_explicit_changes_and_pending_approval() {
        assert_eq!(LoginStatus::Off.change(true), Some(LoginChange::Register));
        assert_eq!(LoginStatus::Off.change(false), None);
        assert_eq!(LoginStatus::On.change(true), None);
        assert_eq!(LoginStatus::On.change(false), Some(LoginChange::Unregister));
        assert_eq!(LoginStatus::NeedsApproval.change(true), None);
        assert_eq!(
            LoginStatus::NeedsApproval.change(false),
            Some(LoginChange::Unregister)
        );
        assert_eq!(LoginStatus::Unavailable.change(true), None);
        assert_eq!(LoginStatus::Unavailable.change(false), None);
    }
}
