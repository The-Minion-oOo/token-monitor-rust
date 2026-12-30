//! What the popover asks macOS itself.

use super::{Foreground, Raise, State};
use crate::windows::native::{HWND, handle_of, window};
use crate::windows::surface::{Rect, from_points, to_points};
use objc2::{ClassType, MainThreadMarker, msg_send};
use objc2_app_kit::{NSApplication, NSPanel, NSWindowCollectionBehavior, NSWindowStyleMask};

pub(in crate::windows) fn foreground(own: HWND) -> Foreground {
    let Some(mtm) = MainThreadMarker::new() else {
        return Foreground::Nothing;
    };
    let app = NSApplication::sharedApplication(mtm);
    match app.keyWindow() {
        Some(key) if handle_of(&key) == own => Foreground::Window,
        // Such as the file picker. The small windows of the app never have the focus.
        Some(key) if unsafe { msg_send![&*key, isKindOfClass: NSPanel::class()] } => {
            Foreground::Dialog
        }
        Some(_) => Foreground::Other,
        None if app.isActive() => Foreground::Nothing,
        None => Foreground::Other,
    }
}

/// Lets the window open on the space in front, also beside a full-screen app.
pub(super) fn open_everywhere(own: HWND) {
    if let Some(window) = window(own) {
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::MoveToActiveSpace
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
    }
}

pub(super) fn is_focused(own: HWND) -> bool {
    window(own).is_some_and(|window| window.isKeyWindow())
}

pub(super) fn is_minimized(own: HWND) -> bool {
    window(own).is_some_and(|window| window.isMiniaturized())
}

pub(in crate::windows) fn is_maximized(own: HWND) -> bool {
    // A window that can't be resized always says yes.
    window(own).is_some_and(|window| {
        window.styleMask().contains(NSWindowStyleMask::Resizable) && window.isZoomed()
    })
}

pub(super) fn hide(own: HWND) {
    if let Some(window) = window(own) {
        window.orderOut(None);
    }
}

pub(super) fn change_state(own: HWND, state: State, _maximize_later: bool) {
    let zoomed = is_maximized(own);
    let Some(window) = window(own) else { return };
    match state {
        State::Minimized => window.miniaturize(None),
        State::Normal => {
            if window.isMiniaturized() {
                window.deminiaturize(None);
            }
            if zoomed {
                window.zoom(None);
            }
        }
    }
}

pub(super) fn place(own: HWND, raise: Raise, x: i32, y: i32) -> bool {
    let Some(window) = window(own) else {
        return false;
    };
    let at = from_points(window.frame());
    window.setFrameOrigin(to_points(Rect { x, y, ..at }).origin);
    if raise == Raise::Show {
        window.orderFrontRegardless();
    }
    true
}

pub(in crate::windows) fn window_rect(own: HWND) -> Option<Rect> {
    window(own).map(|window| from_points(window.frame()))
}
