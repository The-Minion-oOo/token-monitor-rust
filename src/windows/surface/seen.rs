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

/// Whether nobody can see the windows now.
#[derive(Default)]
pub(in crate::windows) struct Unseen {
    locked: bool,
    dark: bool,
}

impl Unseen {
    pub fn is_now(&self) -> bool {
        self.locked || self.dark
    }

    /// Takes in a `WM_WTSSESSION_CHANGE` or `WM_POWERBROADCAST`.
    pub fn read(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        match (message, wparam as u32) {
            (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => self.locked = true,
            (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => self.locked = false,
            (WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE) => {
                // The only setting a window asks for. Its number is 0 while the displays are off.
                let setting = unsafe { (lparam as *const POWERBROADCAST_SETTING).as_ref() };
                self.dark = setting.is_some_and(|setting| setting.Data[0] == 0);
            }
            _ => (),
        }
    }
}
