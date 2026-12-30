//! What the menu bar item asks macOS itself.

use super::super::surface::{Rect, from_points};
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::runtime::Bool;
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNUserNotificationCenter,
};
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

/// The menu bar shows pictures with a height of 22 points, and this is sharp on every display.
pub(super) fn icon_size() -> i32 {
    44
}

/// The icon's place on the screen, in the pixels of the app.
pub(super) fn bounds(icon: &TrayIcon) -> Option<Rect> {
    let mtm = MainThreadMarker::new()?;
    let window = icon.ns_status_item()?.button(mtm)?.window()?;
    Some(from_points(window.frame()))
}

/// Shows a notification of the app. macOS asks once whether it may, when there is a first one.
pub(super) fn notify(_icon: &TrayIcon, title: &str, text: &str, _warning: bool) {
    // A program outside of an app bundle has no notifications.
    if !super::super::startup::is_bundled() {
        return;
    }
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(text));
    // One with the same name would replace the last one.
    let name = NSString::from_str(&uuid::Uuid::new_v4().to_string());
    let request =
        UNNotificationRequest::requestWithIdentifier_content_trigger(&name, &content, None);
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let sender = center.clone();
    let answer = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
        if granted.as_bool() {
            sender.addNotificationRequest_withCompletionHandler(&request, None);
        }
    });
    center
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &answer);
}
