use super::dashboard_display_mode;
use super::native::HWND;
use crate::desktop_locale::Text;
use eframe::egui::{Context, ViewportId};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
#[cfg_attr(target_os = "linux", path = "unix/backdrop.rs")]
#[cfg_attr(target_os = "macos", path = "mac/backdrop.rs")]
mod system;

#[cfg(windows)]
pub(super) use system::theme_choice;
use system::*;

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
    /// What the setup offers, and the first one is what it starts with.
    #[cfg(windows)]
    pub(super) const MATERIALS: &[Self] = &[Self::Accent, Self::Acrylic, Self::Mica];
    #[cfg(target_os = "macos")]
    pub(super) const MATERIALS: &[Self] = &[Self::Acrylic, Self::Transparent];
    #[cfg(target_os = "linux")]
    pub(super) const MATERIALS: &[Self] = &[Self::Transparent, Self::Solid];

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
            Self::Acrylic if cfg!(target_os = "macos") => Text::FrostedGlass,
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
        // macOS has one material, and Linux none. A window there lets through what is behind it.
        let selected = match selected {
            Self::Inherit | Self::Solid | Self::Transparent => selected,
            _ if cfg!(all(target_os = "linux", not(test))) => Self::Transparent,
            _ if cfg!(all(target_os = "macos", not(test))) => Self::Acrylic,
            _ => selected,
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
#[cfg_attr(not(windows), allow(dead_code))]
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
        set_dark(window, dark);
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
        !self.system_backdrop_available || remove_system_backdrop(window)
    }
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
                dwm_type: None,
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
