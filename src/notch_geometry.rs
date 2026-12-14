use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum NotchMode {
    #[default]
    Off,
    Auto,
    Notch,
    Pill,
}

#[cfg(target_os = "macos")]
impl NotchMode {
    pub(crate) const CHOICES: [Self; 4] = [Self::Off, Self::Auto, Self::Notch, Self::Pill];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Auto => "Auto",
            Self::Notch => "Notch",
            Self::Pill => "Pill",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct Rect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl Rect {
    fn right(self) -> f64 {
        self.x + self.width
    }

    fn top(self) -> f64 {
        self.y + self.height
    }

    fn valid(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .into_iter()
            .all(f64::is_finite)
            && self.width > 0.0
            && self.height > 0.0
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Screen {
    pub(crate) bounds: Rect,
    pub(crate) safe_top: f64,
    pub(crate) left: Rect,
    pub(crate) right: Rect,
    pub(crate) scale: f64,
}

impl Screen {
    fn camera(self) -> Option<(f64, f64)> {
        let top_aligned = |aux: Rect| {
            aux.valid()
                && (aux.top() - self.bounds.top()).abs() <= 1.0
                && (aux.height - self.safe_top).abs() <= 1.0
        };
        let gap_left = self.left.right();
        let gap_right = self.right.x;
        (self.safe_top > 0.0
            && self.safe_top < self.bounds.height / 4.0
            && gap_left >= self.bounds.x
            && gap_right <= self.bounds.right()
            && gap_right > gap_left
            && top_aligned(self.left)
            && top_aligned(self.right))
        .then_some(((gap_left + gap_right) / 2.0, gap_right - gap_left))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Pose {
    #[default]
    Closed,
    Peek,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Layout {
    pub(crate) frame: Rect,
    pub(crate) camera_gap: f64,
    pub(crate) band: f64,
    pub(crate) attached: bool,
}

pub(crate) fn layout(screen: Screen, mode: NotchMode, pose: Pose) -> Option<Layout> {
    if mode == NotchMode::Off || !screen.bounds.valid() {
        return None;
    }
    let camera = screen.camera();
    let attached = mode == NotchMode::Notch || (mode == NotchMode::Auto && camera.is_some());
    let (center, gap) = camera.unwrap_or((screen.bounds.x + screen.bounds.width / 2.0, 0.0));
    let gap = if attached { gap } else { 0.0 };
    let band = if attached && gap > 0.0 {
        screen.safe_top
    } else {
        32.0
    };
    let inset = if attached {
        0.0
    } else {
        camera.map_or(6.0, |_| screen.safe_top + 6.0)
    };
    let closed_width = if gap > 0.0 { gap + 168.0 } else { 186.0 };
    let (width, height) = match pose {
        Pose::Closed => (closed_width, band),
        Pose::Peek => (closed_width + 20.0, band + 5.0),
        Pose::Open => (closed_width.max(380.0), band + 54.0),
    };
    let scale = if screen.scale.is_finite() && screen.scale > 0.0 {
        screen.scale
    } else {
        1.0
    };
    let width = width.min(screen.bounds.width);
    let inset = inset.min((screen.bounds.height - 1.0).max(0.0));
    let height = height.min(screen.bounds.height - inset).max(1.0);
    let x = ((center - width / 2.0) * scale).round() / scale;
    Some(Layout {
        frame: Rect {
            x: x.clamp(screen.bounds.x, screen.bounds.right() - width),
            y: screen.bounds.top() - inset - height,
            width,
            height,
        },
        camera_gap: gap,
        band: band.min(height),
        attached,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Screen {
        Screen {
            bounds: Rect {
                x: -924.0,
                y: -100.0,
                width: 1000.0,
                height: 700.0,
            },
            safe_top: 32.0,
            left: Rect {
                x: -924.0,
                y: 568.0,
                width: 430.0,
                height: 32.0,
            },
            right: Rect {
                x: -315.0,
                y: 568.0,
                width: 391.0,
                height: 32.0,
            },
            scale: 2.0,
        }
    }

    #[test]
    fn asymmetric_camera_gap_stays_centered_in_retina_points() {
        let screen = screen();
        let notch = layout(screen, NotchMode::Auto, Pose::Closed).unwrap();
        assert!(notch.attached);
        assert_eq!(notch.camera_gap, 179.0);
        assert_eq!(notch.frame.x + notch.frame.width / 2.0, -404.5);
        assert_eq!(notch.frame.top(), 600.0);
        let pill = layout(screen, NotchMode::Pill, Pose::Open).unwrap();
        assert!(!pill.attached);
        assert_eq!(pill.frame.top(), 562.0);
        assert_eq!(pill.camera_gap, 0.0);
    }

    #[test]
    fn auto_uses_a_pill_when_the_display_has_no_valid_camera_band() {
        let screen = Screen {
            safe_top: 0.0,
            ..screen()
        };
        let pill = layout(screen, NotchMode::Auto, Pose::Peek).unwrap();
        assert!(!pill.attached);
        assert_eq!(pill.frame.top(), 594.0);
        assert_eq!(pill.frame.x + pill.frame.width / 2.0, -424.0);
        assert!(layout(screen, NotchMode::Off, Pose::Open).is_none());
    }
}
