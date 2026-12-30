use super::dashboard_display_mode;
use crate::desktop_locale::Text;
use eframe::egui::{Context, ViewportId};
use serde::{Deserialize, Serialize};
use std::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Background {
    Solid,
    Transparent,
    Acrylic,
    Mica,
    MicaAlt,
    Accent,
    #[default]
    #[serde(other)]
    Inherit,
}

impl Background {
    pub(super) const ALL: [Self; 6] = [
        Self::Inherit,
        Self::Solid,
        Self::Acrylic,
        Self::Mica,
        Self::MicaAlt,
        Self::Accent,
    ];

    pub(super) const MAIN_STYLES: [Self; 4] =
        [Self::Acrylic, Self::Accent, Self::Mica, Self::MicaAlt];

    pub(super) fn main_style(self) -> Self {
        match self {
            Self::Inherit | Self::Solid | Self::Transparent => Self::Acrylic,
            style => style,
        }
    }

    pub(super) fn dashboard_choice(self) -> Self {
        if self == Self::Transparent {
            Self::Inherit
        } else {
            self
        }
    }

    pub(super) fn label(self) -> Text {
        match self {
            Self::Inherit => Text::DashboardBackgroundInherit,
            Self::Solid => Text::DashboardBackgroundSolid,
            Self::Transparent => Text::GlassBackdropTransparent,
            Self::Acrylic => Text::DashboardBackgroundAcrylic,
            Self::Mica => Text::DashboardBackgroundMica,
            Self::MicaAlt => Text::DashboardBackgroundMicaAlt,
            Self::Accent => Text::DashboardBackgroundAccent,
        }
    }

    pub(super) fn needs_system_backdrop(self) -> bool {
        matches!(self, Self::Mica | Self::MicaAlt)
    }

    fn effective(self, inherited: Self, system_backdrop_available: bool, allowed: bool) -> Surface {
        if !allowed {
            return Surface::Solid;
        }
        let selected = if self == Self::Inherit {
            inherited
        } else {
            self
        };
        match selected {
            Self::Inherit | Self::Solid => Surface::Solid,
            Self::Transparent => Surface::Transparent,
            Self::Mica if system_backdrop_available => Surface::Mica,
            Self::MicaAlt if system_backdrop_available => Surface::MicaAlt,
            Self::Acrylic | Self::Mica | Self::MicaAlt => Surface::Acrylic,
            Self::Accent => Surface::Accent,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Surface {
    Solid,
    Transparent,
    Acrylic,
    Mica,
    MicaAlt,
    Accent,
}

impl Surface {
    fn tint_alpha(self, requested_alpha: u8) -> u8 {
        if self == Self::Solid {
            255
        } else {
            requested_alpha
        }
    }

    fn dwm_type(self) -> i32 {
        match self {
            Self::Solid | Self::Transparent | Self::Accent => DWMSBT_NONE,
            Self::Acrylic => DWMSBT_TRANSIENTWINDOW,
            Self::Mica => DWMSBT_MAINWINDOW,
            Self::MicaAlt => DWMSBT_TABBEDWINDOW,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct Presentation {
    requested: Background,
    effective: Surface,
    dwm_type: Option<i32>,
    pub(super) system_backdrop_available: bool,
    pub(super) translucent: bool,
    #[serde(skip)]
    tint_alpha: u8,
}

impl Presentation {
    pub(super) fn applied_background(self) -> Background {
        match self.effective {
            Surface::Solid => Background::Solid,
            Surface::Transparent => Background::Transparent,
            Surface::Acrylic => Background::Acrylic,
            Surface::Mica => Background::Mica,
            Surface::MicaAlt => Background::MicaAlt,
            Surface::Accent => Background::Accent,
        }
    }

    pub(super) fn alpha(self) -> u8 {
        self.tint_alpha
    }

    pub(super) fn accent_missing(self) -> bool {
        (self.requested, self.effective) == (Background::Accent, Surface::Acrylic)
    }
}

const POLICY_CHECK: Duration = Duration::from_secs(30);
const POLICY_RECHECK: Duration = Duration::from_secs(2);

static POLICY_CHANGES: AtomicU32 = AtomicU32::new(0);
static POLICY_WAKE: OnceLock<Context> = OnceLock::new();

pub(super) fn wake_on_policy_change(ctx: &Context) {
    let _ = POLICY_WAKE.set(ctx.clone());
}

/// Windows sends WM_SETTINGCHANGE for transparency, contrast and animation changes.
pub(super) fn settings_changed() {
    POLICY_CHANGES.fetch_add(1, Ordering::Relaxed);
    if let Some(ctx) = POLICY_WAKE.get() {
        ctx.request_repaint_of(ViewportId::ROOT);
        ctx.request_repaint_of(super::dashboard_window::id());
    }
}

#[derive(Default)]
pub(super) struct Native {
    window: Option<HWND>,
    system_backdrop_available: bool,
    current: Option<(Surface, bool, Presentation)>,
    accent_needs_cleanup: bool,
    retry_after: Option<Instant>,
    next_policy_read: Option<Instant>,
    /// Whether that read follows a change that Windows announced.
    recheck: bool,
    policy_changes: u32,
    transparency_allowed: bool,
}

impl Native {
    /// How soon to draw again after Windows announced a change. The slow check draws nothing
    /// by itself and runs with the next frame.
    pub(super) fn policy_wait(&self) -> Option<Duration> {
        self.next_policy_read
            .filter(|_| self.recheck)
            .map(|next| next.saturating_duration_since(Instant::now()))
    }

    fn read_policy(&mut self, now: Instant, changes: u32, read: impl FnOnce() -> bool) {
        let announced = changes != self.policy_changes;
        if announced || self.next_policy_read.is_none_or(|due| now >= due) {
            self.policy_changes = changes;
            self.transparency_allowed = read();
            // Read again soon after a broadcast in case the value is saved after it.
            // The slow check covers changes that Windows did not announce.
            self.recheck = announced;
            let wait = if announced {
                POLICY_RECHECK
            } else {
                POLICY_CHECK
            };
            self.next_policy_read = Some(now + wait);
        }
    }

    pub(super) fn retry_at(&self) -> Option<Instant> {
        self.retry_after
    }

    pub(super) fn sync(
        &mut self,
        root: HWND,
        requested: Background,
        inherited: Background,
        dark: bool,
        tint_alpha: u8,
    ) -> Option<Presentation> {
        let window = self
            .window
            .filter(|&window| dashboard_display_mode::is_dashboard(window))
            .or_else(|| dashboard_display_mode::find(root))?;
        self.sync_window(window, requested, inherited, dark, tint_alpha)
    }

    pub(super) fn refresh_policy(&mut self) {
        self.next_policy_read = None;
    }

    pub(super) fn sync_window(
        &mut self,
        window: HWND,
        requested: Background,
        inherited: Background,
        dark: bool,
        tint_alpha: u8,
    ) -> Option<Presentation> {
        if self.window != Some(window) {
            *self = Self {
                window: Some(window),
                system_backdrop_available: dwm_type(window).is_some(),
                ..Self::default()
            };
        }
        let now = Instant::now();
        let changes = POLICY_CHANGES.load(Ordering::Relaxed);
        self.read_policy(now, changes, system_transparency);
        let target = requested.effective(
            inherited,
            self.system_backdrop_available,
            self.transparency_allowed,
        );
        if let Some((old_target, old_dark, mut presentation)) = self.current
            && old_target == target
            && old_dark == dark
            && self.retry_after.is_none()
        {
            presentation.requested = requested;
            presentation.tint_alpha = presentation.effective.tint_alpha(tint_alpha);
            self.current = Some((target, dark, presentation));
            return Some(presentation);
        }
        if self.retry_after.is_some_and(|due| now < due) {
            return self.current.map(|(_, _, presentation)| presentation);
        }
        self.retry_after = None;
        let effective = self.apply(window, target, dark);
        if let Some(effective) = effective {
            let presentation = Presentation {
                requested,
                effective,
                dwm_type: dwm_type(window),
                system_backdrop_available: self.system_backdrop_available,
                translucent: effective != Surface::Solid,
                tint_alpha: effective.tint_alpha(tint_alpha),
            };
            self.current = Some((target, dark, presentation));
            Some(presentation)
        } else {
            // A partial Accent transition may have changed native state. Paint
            // opaque until cleanup can complete and the requested mode is applied.
            self.current = None;
            self.retry_after = Some(now + Duration::from_millis(350));
            None
        }
    }

    fn apply(&mut self, window: HWND, target: Surface, dark: bool) -> Option<Surface> {
        if self.accent_needs_cleanup && !clear_accent(window) {
            return None;
        }
        self.accent_needs_cleanup = false;
        set_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
        if target == Surface::Accent
            && let Some(policy) = accent_api()
        {
            if !self.clear_system_backdrop(window) {
                return None;
            }
            self.accent_needs_cleanup = true;
            if set_accent(window, policy) {
                return Some(Surface::Accent);
            }
            if !clear_accent(window) {
                return None;
            }
            self.accent_needs_cleanup = false;
        }
        let target = if target == Surface::Accent {
            Surface::Acrylic
        } else {
            target
        };
        if matches!(target, Surface::Solid | Surface::Transparent) {
            return self.remove_system_material(window).then_some(target);
        }
        if show_system_backdrop(window, target) {
            return Some(target);
        }
        if matches!(target, Surface::Mica | Surface::MicaAlt)
            && show_system_backdrop(window, Surface::Acrylic)
        {
            return Some(Surface::Acrylic);
        }
        self.remove_system_material(window)
            .then_some(Surface::Solid)
    }

    fn remove_system_material(&self, window: HWND) -> bool {
        self.clear_system_backdrop(window) && extend_frame(window, 0)
    }

    fn clear_system_backdrop(&self, window: HWND) -> bool {
        !self.system_backdrop_available
            || (set_attribute(window, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE)
                && dwm_type(window) == Some(DWMSBT_NONE))
    }
}

fn dwm_type(window: HWND) -> Option<i32> {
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
fn extend_frame(window: HWND, size: i32) -> bool {
    let margins = MARGINS {
        cxLeftWidth: size,
        cxRightWidth: 0,
        cyTopHeight: 0,
        cyBottomHeight: 0,
    };
    unsafe { DwmExtendFrameIntoClientArea(window, &margins) >= 0 }
}

fn show_system_backdrop(window: HWND, kind: Surface) -> bool {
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
struct CompositionData {
    attribute: u32,
    value: *const c_void,
    size: usize,
}

type CompositionApi = unsafe extern "system" fn(HWND, *const CompositionData) -> i32;

fn accent_api() -> Option<CompositionApi> {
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

fn set_accent(window: HWND, call: CompositionApi) -> bool {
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

fn clear_accent(window: HWND) -> bool {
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

/// Whether Windows shows transparency, read again after it announced a change.
pub(super) fn transparency_allowed() -> bool {
    static LAST: Mutex<Option<(u32, bool)>> = Mutex::new(None);
    let changes = POLICY_CHANGES.load(Ordering::Relaxed);
    let mut last = LAST.lock().expect("transparency");
    match *last {
        Some((at, allowed)) if at == changes => allowed,
        _ => last.insert((changes, system_transparency())).1,
    }
}

fn system_transparency() -> bool {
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
pub(super) fn theme_choice(name: windows_sys::core::PCWSTR) -> Option<u32> {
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
    fn only_an_announced_change_draws_a_frame_to_look_again() {
        let mut native = Native::default();
        let start = Instant::now();
        native.read_policy(start, 0, || true);
        assert!(native.transparency_allowed && native.policy_wait().is_none());
        native.read_policy(start + POLICY_CHECK / 2, 0, || unreachable!());
        native.read_policy(start + POLICY_CHECK, 0, || false);
        assert!(!native.transparency_allowed && native.policy_wait().is_none());
        native.read_policy(start + POLICY_CHECK, 1, || true);
        assert!(native.transparency_allowed && native.policy_wait().is_some());
        native.read_policy(start + POLICY_CHECK + POLICY_RECHECK, 1, || true);
        assert!(native.policy_wait().is_none());
    }

    #[test]
    fn transparent_mode_inherits_the_tint_and_respects_windows_accessibility() {
        assert_eq!(
            Background::Transparent.dashboard_choice(),
            Background::Inherit
        );
        for (selected, inherited, allowed, expected) in [
            (
                Background::Transparent,
                Background::Solid,
                true,
                Surface::Transparent,
            ),
            (
                Background::Inherit,
                Background::Transparent,
                true,
                Surface::Transparent,
            ),
            (
                Background::Solid,
                Background::Transparent,
                true,
                Surface::Solid,
            ),
            (
                Background::Mica,
                Background::Transparent,
                true,
                Surface::Mica,
            ),
            (
                Background::Transparent,
                Background::Solid,
                false,
                Surface::Solid,
            ),
            (
                Background::Inherit,
                Background::Transparent,
                false,
                Surface::Solid,
            ),
        ] {
            let effective = selected.effective(inherited, true, allowed);
            assert_eq!(effective, expected);
            let presentation = Presentation {
                requested: selected,
                effective,
                dwm_type: Some(effective.dwm_type()),
                system_backdrop_available: true,
                translucent: effective != Surface::Solid,
                tint_alpha: effective.tint_alpha(179),
            };
            let expected_alpha = if effective == Surface::Solid {
                255
            } else {
                179
            };
            assert_eq!(presentation.alpha(), expected_alpha);
            if effective == Surface::Transparent {
                assert_eq!(presentation.dwm_type, Some(DWMSBT_NONE));
            }
        }
    }

    #[test]
    fn requested_background_respects_the_main_window_and_windows_preferences() {
        assert_eq!(
            Background::Inherit.effective(Background::Solid, true, true),
            Surface::Solid
        );
        assert_eq!(
            Background::Inherit.effective(Background::Mica, true, true),
            Surface::Mica
        );
        assert_eq!(
            Background::MicaAlt.effective(Background::Solid, true, true),
            Surface::MicaAlt
        );
        assert_eq!(
            Background::Inherit.effective(Background::Mica, false, true),
            Surface::Acrylic
        );
        assert_eq!(
            Background::Accent.effective(Background::Acrylic, true, false),
            Surface::Solid
        );
        assert_eq!(
            Background::Inherit.effective(Background::Accent, true, true),
            Surface::Accent
        );
        assert_eq!(
            serde_json::from_str::<Background>(r#""unsupported""#).unwrap(),
            Background::Inherit
        );
    }
}
