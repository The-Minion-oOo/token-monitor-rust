//! What the tray asks Windows itself.

use super::super::dashboard_backdrop;
use super::super::surface::Rect;
use tray_icon::TrayIcon;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{
    NIF_INFO, NIIF_INFO, NIIF_RESPECT_QUIET_TIME, NIIF_WARNING, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SM_CXSMICON};
use windows_sys::w;

/// The taskbar of Windows is always there, or comes back.
pub(super) fn is_missing(_icon: &TrayIcon) -> bool {
    false
}

/// The icon's place on the screen, in physical pixels.
pub(super) fn bounds(icon: &TrayIcon) -> Option<Rect> {
    icon.rect().map(|bounds| Rect {
        x: bounds.position.x as i32,
        y: bounds.position.y as i32,
        width: bounds.size.width as i32,
        height: bounds.size.height as i32,
    })
}

pub(super) fn light_taskbar() -> bool {
    dashboard_backdrop::theme_choice(w!("SystemUsesLightTheme")) == Some(1)
}

pub(super) fn icon_size() -> i32 {
    let size = unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), std::ptr::null());
        let dpi = match GetDpiForWindow(taskbar) {
            0 => 96,
            dpi => dpi,
        };
        GetSystemMetricsForDpi(SM_CXSMICON, dpi)
    };
    size.clamp(16, 64)
}

/// Shows a notification from the tray icon.
pub(super) fn notify(icon: &TrayIcon, title: &str, text: &str, warning: bool) {
    let kind = if warning { NIIF_WARNING } else { NIIF_INFO };
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: icon.window_handle(),
        uFlags: NIF_INFO,
        dwInfoFlags: kind | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    write_text(&mut data.szInfoTitle, title);
    write_text(&mut data.szInfo, text);
    // tray-icon numbers its icons from 1 and doesn't tell the number. The app makes a single
    // icon when it starts, which keeps its number while it is hidden and when Explorer starts
    // again, so the first few are enough. Windows only takes the one that belongs to this window.
    for id in 1..=8 {
        data.uID = id;
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } != 0 {
            break;
        }
    }
}

/// Writes as many whole characters as fit before the final zero.
fn write_text(space: &mut [u16], text: &str) {
    let mut at = 0;
    for letter in text.chars() {
        let end = at + letter.len_utf16();
        if end >= space.len() {
            break;
        }
        letter.encode_utf16(&mut space[at..end]);
        at = end;
    }
    space[at..].fill(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_notification_ends_with_a_whole_character() {
        let mut space = [7; 6];
        write_text(&mut space, "abcd🦀");
        assert_eq!(String::from_utf16_lossy(&space), "abcd\0\0");
        write_text(&mut space, "abc🦀d");
        assert_eq!(String::from_utf16_lossy(&space), "abc🦀\0");
        write_text(&mut space, "é");
        assert_eq!(String::from_utf16_lossy(&space), "é\0\0\0\0\0");
    }
}
