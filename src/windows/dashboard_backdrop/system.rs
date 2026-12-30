//! The materials that Windows draws behind a window.

use super::Surface;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{
    DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BB_TRANSITIONONMAXIMIZED, DWM_BLURBEHIND,
    DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmEnableBlurBehindWindow,
    DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

impl Surface {
    pub(super) fn dwm_type(self) -> i32 {
        match self {
            Self::Solid | Self::Transparent | Self::Accent => DWMSBT_NONE,
            Self::Acrylic => DWMSBT_TRANSIENTWINDOW,
            Self::Mica => DWMSBT_MAINWINDOW,
            Self::MicaAlt => DWMSBT_TABBEDWINDOW,
        }
    }
}

pub(super) fn set_dark(window: HWND, dark: bool) {
    set_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
}

pub(super) fn remove_system_backdrop(window: HWND) -> bool {
    set_attribute(window, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE)
        && dwm_type(window) == Some(DWMSBT_NONE)
}

pub(super) fn dwm_type(window: HWND) -> Option<i32> {
    let mut value = 0_i32;
    let result = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            ptr::from_mut(&mut value).cast(),
            size_of::<i32>() as u32,
        )
    };
    (result >= 0).then_some(value)
}

fn set_attribute(window: HWND, name: i32, value: i32) -> bool {
    unsafe {
        DwmSetWindowAttribute(
            window,
            name as u32,
            ptr::from_ref(&value).cast(),
            size_of::<i32>() as u32,
        ) >= 0
    }
}

/// Lets the material cover the window. It reaches in from the side only, because Windows
/// draws its own caption buttons behind the app's wherever the frame has a top margin.
pub(super) fn extend_frame(window: HWND, size: i32) -> bool {
    let margins = MARGINS {
        cxLeftWidth: size,
        cxRightWidth: 0,
        cyTopHeight: 0,
        cyBottomHeight: 0,
    };
    unsafe { DwmExtendFrameIntoClientArea(window, &margins) >= 0 }
}

pub(super) fn show_system_backdrop(window: HWND, kind: Surface) -> bool {
    let value = kind.dwm_type();
    set_attribute(window, DWMWA_SYSTEMBACKDROP_TYPE, value)
        && extend_frame(window, i32::from(i16::MAX))
        && dwm_type(window) == Some(value)
}

// Accent is optional on Windows. Resolve the function from the already loaded
// User32 instead of adding a required import to the desktop executable.
#[repr(C)]
struct AccentPolicy {
    state: i32,
    flags: i32,
    color: u32,
    animation: i32,
}

#[repr(C)]
pub(super) struct CompositionData {
    attribute: u32,
    value: *const c_void,
    size: usize,
}

pub(super) type CompositionApi = unsafe extern "system" fn(HWND, *const CompositionData) -> i32;

pub(super) fn accent_api() -> Option<CompositionApi> {
    static API: OnceLock<Option<CompositionApi>> = OnceLock::new();
    *API.get_or_init(|| unsafe {
        let user32 = GetModuleHandleW(windows_sys::w!("user32.dll"));
        if user32.is_null() {
            return None;
        }
        GetProcAddress(user32, windows_sys::s!("SetWindowCompositionAttribute")).map(|entry| {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, CompositionApi>(entry)
        })
    })
}

fn accent_policy(window: HWND, call: CompositionApi, enabled: bool) -> bool {
    let policy = AccentPolicy {
        state: if enabled { 4 } else { 0 },
        flags: 0,
        color: if enabled { 0x3a232323 } else { 0 },
        animation: 0,
    };
    let data = CompositionData {
        attribute: 19,
        value: ptr::from_ref(&policy).cast(),
        size: size_of::<AccentPolicy>(),
    };
    unsafe { call(window, &data) != 0 }
}

pub(super) fn set_accent(window: HWND, call: CompositionApi) -> bool {
    let region = unsafe { CreateRectRgn(0, 0, -1, -1) };
    if region.is_null() {
        return false;
    }
    let blur = DWM_BLURBEHIND {
        dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION | DWM_BB_TRANSITIONONMAXIMIZED,
        fEnable: 1,
        hRgnBlur: region,
        fTransitionOnMaximized: 1,
    };
    let enabled = unsafe {
        let result = DwmEnableBlurBehindWindow(window, &blur);
        DeleteObject(region);
        result >= 0
    };
    enabled && extend_frame(window, i32::from(i16::MAX)) && accent_policy(window, call, true)
}

pub(super) fn clear_accent(window: HWND) -> bool {
    let cleared = accent_api().is_some_and(|call| accent_policy(window, call, false));
    // Restore the empty blur region that Winit installs for a transparent host.
    // Turning off blur here can also remove the system material on the next mode.
    let region = unsafe { CreateRectRgn(0, 0, -1, -1) };
    if region.is_null() {
        return false;
    }
    let blur = DWM_BLURBEHIND {
        dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
        fEnable: 1,
        hRgnBlur: region,
        fTransitionOnMaximized: 0,
    };
    let restored = unsafe {
        let result = DwmEnableBlurBehindWindow(window, &blur);
        DeleteObject(region);
        result >= 0
    };
    cleared & restored & extend_frame(window, 0)
}

pub(super) fn system_transparency() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    if unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            ptr::from_mut(&mut contrast).cast(),
            0,
        )
    } != 0
        && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
    {
        return false;
    }
    theme_choice(windows_sys::w!("EnableTransparency")) != Some(0)
}

/// Reads one of the choices under Personalization in Windows Settings.
pub(in crate::windows) fn theme_choice(name: windows_sys::core::PCWSTR) -> Option<u32> {
    let mut value = 0_u32;
    let mut bytes = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            ptr::from_mut(&mut value).cast(),
            &mut bytes,
        )
    };
    (result == 0).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transparent_window_asks_for_no_material() {
        assert_eq!(Surface::Transparent.dwm_type(), DWMSBT_NONE);
        assert_ne!(Surface::Acrylic.dwm_type(), DWMSBT_NONE);
    }
}
