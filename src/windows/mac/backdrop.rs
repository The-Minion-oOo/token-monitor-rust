//! The background of a window on macOS: solid, clear or frosted.

use super::super::native::{HWND, window};
use super::super::{material, surface};
use super::Surface;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSVisualEffectView, NSWindowOrderingMode, NSWorkspace,
};

/// The material lies below the view that eframe draws in, because winit needs that one to be the
/// content of the window.
fn frosted(own: HWND) -> Option<Retained<NSVisualEffectView>> {
    let around = unsafe { window(own)?.contentView()?.superview() }?;
    let views = around.subviews().to_vec();
    let mut views = views.into_iter();
    views.find_map(|view| view.downcast::<NSVisualEffectView>().ok())
}

pub(super) fn set_dark(own: HWND, dark: bool) {
    if let Some(view) = frosted(own) {
        material::set_dark(&view, dark);
    }
}

pub(super) fn remove_system_backdrop(own: HWND) -> bool {
    if let Some(view) = frosted(own) {
        view.removeFromSuperview();
    }
    true
}

/// Some number means that there are materials to choose.
pub(super) fn dwm_type(_window: HWND) -> Option<i32> {
    Some(0)
}

pub(super) fn extend_frame(_window: HWND, _size: i32) -> bool {
    true
}

pub(super) fn show_system_backdrop(own: HWND, _kind: Surface) -> bool {
    if frosted(own).is_some() {
        return true;
    }
    let shown = || {
        let mtm = MainThreadMarker::new()?;
        let content = window(own)?.contentView()?;
        let around = unsafe { content.superview() }?;
        let view = material::view(mtm);
        view.setFrame(around.bounds());
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        material::round(&view, material::corner());
        let below = NSWindowOrderingMode::Below;
        around.addSubview_positioned_relativeTo(&view, below, Some(&content));
        Some(())
    };
    shown().is_some()
}

pub(super) fn accent_api() -> Option<()> {
    None
}

pub(super) fn set_accent(_window: HWND, _call: ()) -> bool {
    false
}

pub(super) fn clear_accent(_window: HWND) -> bool {
    true
}

/// Whether macOS shows transparency. An accessibility setting reduces it.
pub(super) fn system_transparency() -> bool {
    surface::mixes_windows()
        && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}
