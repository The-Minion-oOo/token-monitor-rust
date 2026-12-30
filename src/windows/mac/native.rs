//! The windows of the app as macOS knows them. A handle is only a number here, so one of a closed
//! window finds nothing.

use super::HWND;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSView, NSWindow};
use raw_window_handle::RawWindowHandle;

pub(in crate::windows) fn handle_of(window: &NSWindow) -> HWND {
    std::ptr::from_ref(window) as HWND
}

/// The handle of the window that eframe draws in.
pub(in crate::windows) fn handle(raw: RawWindowHandle) -> Option<HWND> {
    let _main_thread = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(raw) = raw else {
        return None;
    };
    // The caller borrows the frame, so its view is alive on this thread.
    let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
    view.window().map(|window| handle_of(&window))
}

fn first(wanted: impl Fn(&NSWindow) -> bool) -> Option<Retained<NSWindow>> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    app.windows()
        .to_vec()
        .into_iter()
        .find(|window| wanted(window))
}

pub(in crate::windows) fn window(handle: HWND) -> Option<Retained<NSWindow>> {
    first(|window| handle_of(window) == handle)
}

pub(in crate::windows) fn titled(title: &str) -> Option<HWND> {
    first(|window| window.title().to_string() == title).map(|window| handle_of(&window))
}
