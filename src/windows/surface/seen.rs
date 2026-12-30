use super::shared::Message;
use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::Power::*;
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Has Windows tell a window when the computer is locked or the displays turn off.
pub(in crate::windows) struct Watch(HWND, HPOWERNOTIFY);

impl Watch {
    pub fn new(window: HWND) -> Self {
        // Without the notices a window counts as seen.
        unsafe {
            WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
            let display = &GUID_SESSION_DISPLAY_STATUS;
            Self(
                window,
                RegisterPowerSettingNotification(window, display, DEVICE_NOTIFY_WINDOW_HANDLE),
            )
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            WTSUnRegisterSessionNotification(self.0);
            if self.1 != 0 {
                UnregisterPowerSettingNotification(self.1);
            }
        }
    }
}

/// What a `WM_WTSSESSION_CHANGE` or `WM_POWERBROADCAST` says.
pub(super) fn change(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Message> {
    match (message, wparam as u32) {
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => Some(Message::Locked(true)),
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => Some(Message::Locked(false)),
        (WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE) => {
            // The only setting a window asks for. Its number is 0 while the displays are off.
            let setting = unsafe { (lparam as *const POWERBROADCAST_SETTING).as_ref() };
            Some(Message::Dark(
                setting.is_some_and(|setting| setting.Data[0] == 0),
            ))
        }
        _ => None,
    }
}
