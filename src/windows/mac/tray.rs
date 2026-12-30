//! What the menu bar item asks macOS itself.

use super::super::surface::{Rect, from_points};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAppearanceCustomization, NSApplication};
use std::process::{Command, Stdio};
use tray_icon::TrayIcon;

/// The menu bar is always there, or comes back.
pub(super) fn is_missing(_icon: &TrayIcon) -> bool {
    false
}

/// Whether the menu bar is light.
pub(super) fn light_taskbar() -> bool {
    MainThreadMarker::new().is_some_and(|mtm| {
        let look = NSApplication::sharedApplication(mtm).effectiveAppearance();
        !look.name().to_string().contains("Dark")
    })
}

/// The menu bar shows icons with a height of 18 points, and this is sharp on every display.
pub(super) fn icon_size() -> i32 {
    36
}

/// The icon's place on the screen, in the pixels of the app.
pub(super) fn bounds(icon: &TrayIcon) -> Option<Rect> {
    let mtm = MainThreadMarker::new()?;
    let window = icon.ns_status_item()?.button(mtm)?.window()?;
    Some(from_points(window.frame()))
}

/// Shows a notification. The texts are arguments and not part of the script.
pub(super) fn notify(_icon: &TrayIcon, title: &str, text: &str, _warning: bool) {
    const SCRIPT: &str = "on run {title, message}\n\
                          display notification message with title title\n\
                          end run";
    let mut command = Command::new("/usr/bin/osascript");
    let streams = command
        .args(["-e", SCRIPT, "--", title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Ok(mut child) = streams.spawn() {
        let waiting = std::thread::Builder::new().name("notification".into());
        let _ = waiting.spawn(move || child.wait());
    }
}
