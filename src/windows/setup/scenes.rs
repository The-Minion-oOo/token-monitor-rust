//! Small drawings of where the app can show itself and of each look.

use super::{Background, Choice, Surface};
use crate::desktop_look::Look;
use crate::windows::theme::hex;
use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};
use std::f32::consts::FRAC_PI_2;

/// Fills an area from its top left to its bottom right corner. The corners are round by `top` and
/// `bottom`.
fn gradient(painter: &Painter, rect: Rect, [top, bottom]: [f32; 2], from: Color32, to: Color32) {
    let color = |at: Pos2| {
        let part = (at - rect.min) / rect.size();
        from.lerp_to_gamma(to, ((part.x + part.y) / 2.0).clamp(0.0, 1.0))
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), color(rect.center()));
    let corners = [
        (rect.right_bottom(), vec2(-1.0, -1.0), bottom),
        (rect.left_bottom(), vec2(1.0, -1.0), bottom),
        (rect.left_top(), vec2(1.0, 1.0), top),
        (rect.right_top(), vec2(-1.0, 1.0), top),
    ];
    for (quarter, (corner, inward, radius)) in corners.into_iter().enumerate() {
        for step in 0..=6 {
            let turn = quarter as f32 + step as f32 / 6.0;
            let at = corner + inward * radius + Vec2::angled(FRAC_PI_2 * turn) * radius;
            mesh.colored_vertex(at, color(at));
        }
    }
    let edge = mesh.vertices.len() as u32 - 1;
    for point in 0..edge {
        mesh.add_triangle(0, 1 + point, 1 + (point + 1) % edge);
    }
    painter.add(Shape::mesh(mesh));
}

struct Scene<'a> {
    painter: &'a Painter,
    area: Rect,
    ink: Color32,
    glass: Color32,
}

impl Scene<'_> {
    /// An area in a drawing of 296 by 138.
    fn at(&self, x: f32, y: f32, width: f32, height: f32) -> Rect {
        let scale = self.area.size() / vec2(296.0, 138.0);
        let place = self.area.min + vec2(x, y) * scale;
        Rect::from_min_size(place, vec2(width, height) * scale)
    }

    fn bar(&self, [x, y, width, height]: [f32; 4], strength: f32) {
        let rect = self.at(x, y, width, height);
        let color = self.ink.gamma_multiply(strength);
        self.painter.rect_filled(rect, rect.height() / 2.0, color);
    }

    fn panel(&self, [x, y, width, height]: [f32; 4], corner: f32) {
        let rect = self.at(x, y, width, height);
        let shade = Color32::from_black_alpha(28);
        for spread in [3.0, 1.5] {
            let shadow = rect.translate(vec2(0.0, 3.0)).expand(spread);
            self.painter.rect_filled(shadow, corner + spread, shade);
        }
        let line = Stroke::new(0.85, self.ink.gamma_multiply(0.18));
        self.painter
            .rect(rect, corner, self.glass, line, StrokeKind::Inside);
    }

    fn ring(&self, x: f32, y: f32, filled: f32) {
        let center = self.at(x, y, 0.0, 0.0).min;
        let track = Stroke::new(2.0, self.ink.gamma_multiply(0.14));
        self.painter.circle_stroke(center, 6.5, track);
        let points = (0..=24).map(|step| {
            let angle = std::f32::consts::TAU * (filled * step as f32 / 24.0 - 0.25);
            center + Vec2::angled(angle) * 6.5
        });
        let arc = Stroke::new(2.0, self.ink.gamma_multiply(0.82));
        self.painter.add(Shape::line(points.collect(), arc));
    }
}

/// A desktop with the surface on it.
pub(super) fn surface(painter: &Painter, area: Rect, look: Look, dark: bool, surface: Surface) {
    let (from, to, glass) = if dark {
        (hex(0x1a1d23), hex(0x101216), hex(0x1c1f25))
    } else {
        (hex(0xe6ebf2), hex(0xd6dfeb), hex(0xffffff))
    };
    let painter = &painter.with_clip_rect(area.intersect(painter.clip_rect()));
    gradient(painter, area, [13.0, 0.0], from, to);
    let scene = Scene {
        painter,
        area,
        ink: look.text,
        glass,
    };
    match surface {
        Surface::Main => {
            scene.panel([98.0, 12.0, 100.0, 114.0], 8.0);
            scene.bar([108.0, 21.0, 26.0, 3.0], 0.42);
            scene.bar([178.0, 21.0, 10.0, 3.0], 0.22);
            scene.bar([108.0, 34.0, 48.0, 8.0], 0.9);
            for (row, width) in [62.0, 44.0, 30.0].into_iter().enumerate() {
                let y = 54.0 + 13.0 * row as f32;
                scene.bar([108.0, y, 80.0, 3.0], 0.12);
                scene.bar([108.0, y, width, 3.0], 0.78);
            }
            for (column, height) in [8.0, 14.0, 10.0, 19.0, 13.0, 23.0, 17.0, 11.0]
                .into_iter()
                .enumerate()
            {
                let x = 108.0 + 10.3 * column as f32;
                let bar = scene.at(x, 118.0 - height, 7.0, height);
                painter.rect_filled(bar, 1.5, look.text.gamma_multiply(0.42));
            }
        }
        Surface::Dock => {
            scene.panel([30.0, 26.0, 140.0, 80.0], 6.0);
            scene.bar([42.0, 38.0, 50.0, 4.0], 0.22);
            scene.bar([42.0, 50.0, 104.0, 3.0], 0.12);
            scene.bar([42.0, 60.0, 84.0, 3.0], 0.12);
            scene.panel([262.0, 24.0, 28.0, 90.0], 10.0);
            for (row, filled) in [0.72, 0.46, 0.88].into_iter().enumerate() {
                scene.ring(276.0, 43.0 + 26.0 * row as f32, filled);
            }
        }
        Surface::Tray => {
            let taskbar = scene.at(0.0, 116.0, 296.0, 22.0);
            painter.rect_filled(taskbar, 0.0, glass);
            for icon in 0..4 {
                let icon = scene.at(112.0 + 19.0 * icon as f32, 121.5, 11.0, 11.0);
                painter.rect_filled(icon, 3.0, look.text.gamma_multiply(0.18));
            }
            let mark = scene.at(222.0, 120.0, 15.0, 14.0);
            painter.rect_filled(mark, 4.0, look.text.gamma_multiply(0.14));
            for (bar, height) in [5.0, 8.0, 10.0].into_iter().enumerate() {
                let x = 225.0 + 3.5 * bar as f32;
                let bar = scene.at(x, 132.0 - height, 2.3, height);
                painter.rect_filled(bar, 0.5, look.text.gamma_multiply(0.9));
            }
            scene.bar([252.0, 122.0, 30.0, 3.0], 0.42);
            scene.bar([258.0, 129.0, 24.0, 3.0], 0.22);
            scene.panel([176.0, 52.0, 106.0, 56.0], 7.0);
            scene.bar([186.0, 62.0, 34.0, 3.5], 0.42);
            scene.bar([186.0, 73.0, 56.0, 7.0], 0.9);
            scene.bar([186.0, 91.0, 86.0, 3.0], 0.12);
            scene.bar([186.0, 91.0, 58.0, 3.0], 0.78);
        }
    }
}

/// A window of a material over a wallpaper.
pub(super) fn material(painter: &Painter, area: Rect, material: Background) {
    let (from, to, fill, line) = match material {
        Background::Accent => (hex(0x1b2a44), hex(0x315b96), 78, 122),
        Background::Mica => (hex(0x3e4754), hex(0x1f232b), 0, 46),
        _ => (hex(0x4b5563), hex(0x181c24), 0, 56),
    };
    gradient(painter, area, [3.0; 2], from, to);
    let fill = match material {
        Background::Accent => Color32::from_rgba_unmultiplied(140, 160, 190, fill),
        Background::Mica => Color32::from_rgba_unmultiplied(42, 46, 54, 209),
        _ => Color32::from_rgba_unmultiplied(28, 30, 35, 189),
    };
    let line = Stroke::new(1.0, Color32::from_white_alpha(line));
    let window = area.shrink2(vec2(9.0, 7.0));
    painter.rect(window, 6.0, fill, line, StrokeKind::Inside);
}

/// A light window, a dark one or half of each.
pub(super) fn theme(painter: &Painter, area: Rect, theme: Choice) {
    let half = |area: Rect, shown: Rect, light: bool| {
        let painter = painter.with_clip_rect(shown.intersect(painter.clip_rect()));
        let (from, to, fill, ink) = if light {
            (hex(0xdde5ef), hex(0xf4f6f9), hex(0xffffff), hex(0x1f1e1c))
        } else {
            (hex(0x272b33), hex(0x121419), hex(0x1c1d20), hex(0xecebe8))
        };
        gradient(&painter, area, [3.0; 2], from, to);
        let window = area.shrink2(vec2(9.0, 8.0));
        let line = Stroke::new(0.75, ink.gamma_multiply(0.16));
        painter.rect(window, 5.0, fill, line, StrokeKind::Inside);
        for (y, width, strength) in [(9.0, 0.62, 0.72), (17.0, 0.86, 0.33)] {
            let size = vec2((window.width() - 16.0) * width, 3.0);
            let bar = Rect::from_min_size(window.min + vec2(8.0, y), size);
            painter.rect_filled(bar, 1.5, ink.gamma_multiply(strength));
        }
    };
    match theme {
        Choice::System => {
            let middle = area.center().x;
            half(area, area.with_max_x(middle), true);
            half(area, area.with_min_x(middle), false);
        }
        theme => half(area, area, theme == Choice::Light),
    }
}
