use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Edge {
    Left,
    #[default]
    Right,
}

#[cfg(any(windows, target_os = "macos"))]
impl Edge {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }
}

#[cfg(any(target_os = "macos", test))]
mod logical {
    use super::Edge;
    use crate::screen_geometry::{Rect, snap};
    use serde::{Deserialize, Serialize};
    use std::time::{Duration, Instant};

    const REVEAL: Duration = Duration::from_millis(140);
    const HIDE: Duration = Duration::from_millis(320);

    #[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub(crate) enum Mode {
        #[default]
        Off,
        AutoHide,
        Always,
        FullscreenAutoHide,
    }

    impl Mode {
        #[cfg(target_os = "macos")]
        pub(crate) const CHOICES: [Self; 4] = [
            Self::Off,
            Self::AutoHide,
            Self::Always,
            Self::FullscreenAutoHide,
        ];

        #[cfg(target_os = "macos")]
        pub(crate) fn label(self) -> &'static str {
            match self {
                Self::Off => "Off",
                Self::AutoHide => "Auto-hide",
                Self::Always => "Always open",
                Self::FullscreenAutoHide => "Auto-hide when the active app is fullscreen",
            }
        }

        pub(crate) fn auto_hide(self, fullscreen: bool) -> bool {
            match self {
                Self::AutoHide => true,
                Self::FullscreenAutoHide => fullscreen,
                Self::Off | Self::Always => false,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
    #[serde(default, rename_all = "camelCase")]
    pub(crate) struct DockSettings {
        pub(crate) mode: Mode,
        pub(crate) edge: Edge,
        pub(crate) display: Option<u32>,
        pub(crate) offset: u8,
    }

    impl Default for DockSettings {
        fn default() -> Self {
            Self {
                mode: Mode::Off,
                edge: Edge::Right,
                display: None,
                offset: 30,
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Display {
        pub(crate) id: Option<u32>,
        pub(crate) work: Rect,
        pub(crate) scale: f64,
    }

    pub(crate) fn select_display(
        displays: impl IntoIterator<Item = Display>,
        preferred: Option<u32>,
    ) -> Option<Display> {
        let mut valid = displays.into_iter().filter(|display| display.work.valid());
        let primary = valid.next()?;
        if let Some(id) = preferred
            && primary.id != Some(id)
        {
            return valid
                .find(|display| display.id == Some(id))
                .or(Some(primary));
        }
        Some(primary)
    }

    pub(crate) fn dock_frame(display: Display, edge: Edge, offset: u8, open: bool) -> Rect {
        let work = display.work;
        let width = if open { 64.0_f64 } else { 10.0_f64 }.min(work.width);
        let rail_height = 174.0_f64.min(work.height);
        let height = if open {
            rail_height
        } else {
            88.0_f64.min(work.height)
        };
        let leading = f64::from(offset.min(100)) / 100.0;
        let center = work.top() - leading * (work.height - rail_height) - rail_height / 2.0;
        let x = match edge {
            Edge::Left => work.x,
            Edge::Right => work.right() - width,
        };
        let y = snap(center - height / 2.0, display.scale).clamp(work.y, work.top() - height);
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[derive(Default)]
    pub(crate) struct Hover {
        pub(crate) open: bool,
        pub(crate) next: Option<(bool, Instant)>,
    }

    impl Hover {
        pub(crate) fn update(
            &mut self,
            auto_hide: bool,
            inside: bool,
            clicked: bool,
            now: Instant,
        ) {
            if !auto_hide || clicked && !self.open {
                self.open = true;
                self.next = None;
            } else if inside == self.open {
                self.next = None;
            } else if let Some((target, when)) = self.next
                && target == inside
            {
                if now >= when {
                    self.open = inside;
                    self.next = None;
                }
            } else {
                self.next = Some((inside, now + if inside { REVEAL } else { HIDE }));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn display(id: u32, x: f64, y: f64, scale: f64) -> Display {
            Display {
                id: Some(id),
                work: Rect {
                    x,
                    y,
                    width: 800.0,
                    height: 600.0,
                },
                scale,
            }
        }

        #[test]
        fn preferred_display_is_used_again_when_it_returns() {
            let primary = display(1, 0.0, 0.0, 1.0);
            let other = display(2, -800.0, 120.0, 2.0);
            let preferred = Some(2);
            assert_eq!(
                select_display([primary, other], preferred).unwrap().id,
                preferred
            );
            assert_eq!(select_display([primary], preferred).unwrap().id, Some(1));
            assert_eq!(
                select_display([primary, other], preferred).unwrap().id,
                preferred
            );
            assert!(select_display([], preferred).is_none());
            for edge in [Edge::Left, Edge::Right] {
                let open = dock_frame(other, edge, 30, true);
                let closed = dock_frame(other, edge, 30, false);
                assert_eq!(open.y + open.height / 2.0, closed.y + closed.height / 2.0);
                assert_eq!(open.width, 64.0);
                assert_eq!(closed.width, 10.0);
                match edge {
                    Edge::Left => assert_eq!(open.x, other.work.x),
                    Edge::Right => assert_eq!(open.right(), other.work.right()),
                }
            }
            assert_eq!(DockSettings::default().mode, Mode::Off);
        }

        #[test]
        fn fullscreen_auto_hide_keeps_the_handle_and_observes_both_hover_delays() {
            let now = Instant::now();
            let mut dock = Hover::default();
            let mode = Mode::FullscreenAutoHide;
            assert!(!Mode::Always.auto_hide(true));
            assert!(Mode::AutoHide.auto_hide(false));
            dock.update(mode.auto_hide(false), false, false, now);
            assert!(dock.open);
            dock.update(mode.auto_hide(true), false, false, now);
            dock.update(true, false, false, now + HIDE - Duration::from_millis(1));
            assert!(dock.open);
            dock.update(true, false, false, now + HIDE);
            assert!(!dock.open);
            dock.update(true, true, false, now + HIDE);
            dock.update(true, true, false, now + HIDE + REVEAL);
            assert!(dock.open);
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use logical::{Display, DockSettings, Hover, Mode, dock_frame, select_display};
