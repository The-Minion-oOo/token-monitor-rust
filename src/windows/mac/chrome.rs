//! The frame of a window without system decorations. macOS resizes it at its edges, and winit
//! asks for the rest.

use super::super::material::corner;
use super::super::native::{HWND, window};
use super::CaptionPixels;
use eframe::egui::Context;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

#[path = "../unix/no_taskbar.rs"]
pub(super) mod taskbar;

/// Rounds the corners of everything in the window.
pub(in crate::windows) fn decorate(own: HWND) {
    let Some(window) = window(own) else { return };
    let around = window
        .contentView()
        .and_then(|content| unsafe { content.superview() });
    if let Some(around) = around {
        around.setWantsLayer(true);
        if let Some(layer) = around.layer() {
            layer.setCornerRadius(corner().into());
            layer.setMasksToBounds(true);
        }
    }
    window.setHasShadow(true);
    window.invalidateShadow();
}

/// The window itself has round corners here.
pub(in crate::windows) fn corners(_ctx: &Context) -> u8 {
    0
}

pub(super) fn install_frame(own: HWND) {
    decorate(own);
}

/// Shows the app in the Dock and among the open apps, or only its windows.
pub(super) fn skip_taskbar(_frame: &eframe::Frame, hidden: bool) -> bool {
    let policy = match hidden {
        true => NSApplicationActivationPolicy::Accessory,
        false => NSApplicationActivationPolicy::Regular,
    };
    MainThreadMarker::new()
        .is_some_and(|mtm| NSApplication::sharedApplication(mtm).setActivationPolicy(policy))
}

/// `move_handle` does on macOS what Windows does with this.
pub(super) fn set_caption(_window: HWND, _caption: CaptionPixels) -> bool {
    true
}

/// macOS resizes the window at its edges by itself.
pub(in crate::windows) fn edges(_ctx: &Context) {}
