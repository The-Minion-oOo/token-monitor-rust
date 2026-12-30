//! Small drawings of where the app can show itself and of each look.

use super::{Background, Choice, Surface};
use crate::desktop_look::Look;
use crate::windows::theme::hex;
use eframe::egui::epaint::CubicBezierShape;
use eframe::egui::{
    Color32, CornerRadius, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Shadow, Shape, Stroke,
    Vec2, vec2,
};
use std::f32::consts::FRAC_PI_2;

/// Fills an area with a color for each place, from 0 to 1 in both directions. The corners are
/// round by `top` and `bottom`, and `middle` is where the color changes most.
pub(in crate::windows) fn fill(
    painter: &Painter,
    rect: Rect,
    [top, bottom]: [f32; 2],
    middle: Vec2,
    color: impl Fn(Vec2) -> Color32,
) {
    const RINGS: u32 = 10;
    const STEPS: usize = 8;
    let corners = [
        (rect.right_bottom(), vec2(-1.0, -1.0), bottom),
        (rect.left_bottom(), vec2(1.0, -1.0), bottom),
        (rect.left_top(), vec2(1.0, 1.0), top),
        (rect.right_top(), vec2(-1.0, 1.0), top),
    ];
    // Each point has the half of its soft edge, which only the round parts have.
    let mut edge: Vec<(Pos2, Vec2)> = Vec::new();
    for (quarter, (corner, inward, radius)) in corners.into_iter().enumerate() {
        for step in 0..=STEPS {
            let turn = quarter as f32 + step as f32 / STEPS as f32;
            let out = Vec2::angled(FRAC_PI_2 * turn);
            let at = corner + (inward + out) * radius;
            let soft = out * radius.min(0.5);
            if let (0, Some(&(from, before))) = (step, edge.last()) {
                edge.extend((1..STEPS).map(|part| {
                    let part = part as f32 / STEPS as f32;
                    (from.lerp(at, part), before + (soft - before) * part)
                }));
            }
            edge.push((at, soft));
        }
    }
    let middle = rect.min + middle * rect.size();
    let mut mesh = Mesh::default();
    mesh.colored_vertex(middle, color((middle - rect.min) / rect.size()));
    let count = edge.len() as u32;
    for ring in 0..=RINGS {
        for (point, &(end, soft)) in (0..count).zip(&edge) {
            if ring == RINGS {
                mesh.colored_vertex(end + soft, Color32::TRANSPARENT);
            } else {
                let at = middle.lerp(end - soft, (ring + 1) as f32 / RINGS as f32);
                mesh.colored_vertex(at, color((at - rect.min) / rect.size()));
            }
            let here = 1 + ring * count + point;
            let next = 1 + ring * count + (point + 1) % count;
            if let Some(inner) = here.checked_sub(count).filter(|_| ring > 0) {
                mesh.add_triangle(inner, here, next);
                mesh.add_triangle(inner, next, next - count);
            } else {
                mesh.add_triangle(0, here, next);
            }
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Fills an area from its top left to its bottom right corner.
fn gradient(painter: &Painter, rect: Rect, corners: [f32; 2], from: Color32, to: Color32) {
    fill(painter, rect, corners, vec2(0.5, 0.5), |at| {
        from.lerp_to_gamma(to, (at.x + at.y) / 2.0)
    });
}

/// How much of a round light reaches a place.
fn glow(at: Vec2, middle: Vec2, radius: f32) -> f32 {
    (1.0 - (at - middle).length() / radius).max(0.0)
}

struct Scene<'a> {
    painter: &'a Painter,
    area: Rect,
    ink: Color32,
    glass: Color32,
    dark: bool,
}

impl Scene<'_> {
    /// An area in a drawing of 296 by 138.
    fn at(&self, [x, y, width, height]: [f32; 4]) -> Rect {
        let scale = self.area.size() / vec2(296.0, 138.0);
        let place = self.area.min + vec2(x, y) * scale;
        Rect::from_min_size(place, vec2(width, height) * scale)
    }

    fn tone(&self, strength: f32) -> Color32 {
        let light = if self.dark { 1.0 } else { 0.9 };
        self.ink.gamma_multiply(strength * light)
    }

    fn round(&self, place: [f32; 4], corner: f32, strength: f32) {
        let color = self.tone(strength);
        self.painter.rect_filled(self.at(place), corner, color);
    }

    fn bars(&self, bars: &[([f32; 4], f32)]) {
        for &(place, strength) in bars {
            if place[2] == place[3] {
                let dot = self.at(place);
                let color = self.tone(strength);
                self.painter
                    .circle_filled(dot.center(), dot.height() / 2.0, color);
            } else {
                self.round(place, place[3] / 2.0, strength);
            }
        }
    }

    fn line(&self, x: [f32; 2], y: f32, stroke: Stroke) {
        let line = self.at([x[0], y, x[1] - x[0], 0.0]);
        self.painter.hline(line.x_range(), line.top(), stroke);
    }

    fn hairline(&self, x: [f32; 2], y: f32) {
        self.line(x, y, Stroke::new(0.75, self.tone(0.1)));
    }

    /// The wallpaper, with a light in it.
    fn wall(&self, light: Option<(Vec2, f32)>) {
        let (from, to, bright, most) = if self.dark {
            (hex(0x1a1d23), hex(0x101216), hex(0x94b2da), 0.14)
        } else {
            (hex(0xe6ebf2), hex(0xd6dfeb), Color32::WHITE, 0.72)
        };
        let (middle, radius) = light.unwrap_or((vec2(0.5, 0.5), 0.0));
        fill(self.painter, self.area, [13.0, 0.0], middle, |at| {
            let wall = from.lerp_to_gamma(to, (at.x + at.y) / 2.0);
            let part = if radius > 0.0 {
                glow(at, middle, radius)
            } else {
                0.0
            };
            wall.lerp_to_gamma(bright, most * part)
        });
    }

    /// The strip along the top of the screen.
    fn strip(&self) {
        let color = if self.dark {
            Color32::from_rgba_unmultiplied(8, 10, 14, 107)
        } else {
            Color32::from_white_alpha(184)
        };
        let corner = CornerRadius {
            nw: 13,
            ne: 13,
            ..CornerRadius::ZERO
        };
        let strip = self.at([0.0, 0.0, 296.0, 12.0]);
        let painter = self.painter.with_clip_rect(strip);
        painter.rect_filled(self.area, corner, color);
        self.hairline([0.0, 296.0], 12.0);
    }

    fn shadow(&self, place: Rect, corner: impl Into<CornerRadius>, offset: [i8; 2]) {
        let shadow = Shadow {
            offset,
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(87),
        };
        self.painter.add(shadow.as_shape(place, corner));
    }

    fn edge(&self) -> Stroke {
        Stroke::new(0.85, self.tone(0.18))
    }

    fn panel(&self, place: [f32; 4], offset: [i8; 2], rim: bool) {
        let rect = self.at(place);
        self.shadow(rect, 10, offset);
        crate::desktop_look::bordered(self.painter, rect, 10.0, self.glass, self.edge());
        if rim {
            let rim = Color32::from_white_alpha(if self.dark { 66 } else { 242 });
            let [x, y, width, _] = place;
            let rim = Stroke::new(0.75, rim);
            self.line([x + 10.0, x + width - 10.0], y + 1.0, rim);
        }
    }

    /// Text that starts at `x` and stands on `y`.
    fn mark(&self, x: f32, y: f32, text: &str, size: f32, family: &FontFamily) {
        let font = FontId::new(size, family.clone());
        let ink = self.ink;
        let text = self.painter.layout_no_wrap(text.into(), font, ink);
        let row = text.rows.first().and_then(|row| row.glyphs.first());
        let base = row.map_or(0.0, |glyph| glyph.pos.y);
        let at = self.at([x, y, 0.0, 0.0]).min - vec2(0.0, base);
        self.painter.galley(at, text, ink);
    }

    fn ring(&self, y: f32, filled: f32, strength: f32) {
        let center = self.at([276.0, y, 0.0, 0.0]).min;
        let track = Stroke::new(1.8, self.tone(0.14));
        self.painter.circle_stroke(center, 7.5, track);
        let points = (0..=24).map(|step| {
            let angle = std::f32::consts::TAU * (filled * step as f32 / 24.0 - 0.25);
            center + Vec2::angled(angle) * 7.5
        });
        let arc = Stroke::new(1.8, self.tone(strength));
        self.painter.add(Shape::line(points.collect(), arc));
        self.painter.circle_filled(center, 2.0, self.tone(0.9));
        self.bars(&[([270.0, y + 11.0, 12.0, 2.0], 0.22)]);
    }

    /// A dock that grows out of the right edge of the screen.
    fn dock(&self) {
        let point = |x: f32, y: f32| self.at([x, y, 0.0, 0.0]).min;
        let curve = |points: [Pos2; 4]| {
            let line = Stroke::NONE;
            CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, line)
                .flatten(None)
        };
        // The upper half from the edge of the screen to the left side, and its mirror image.
        let half = |y: &dyn Fn(f32) -> f32| {
            let foot = curve([
                point(296.0, y(10.0)),
                point(296.0, y(18.0)),
                point(290.0, y(21.0)),
                point(283.0, y(21.0)),
            ]);
            let corner = curve([
                point(272.0, y(21.0)),
                point(263.2, y(21.0)),
                point(256.0, y(28.2)),
                point(256.0, y(37.0)),
            ]);
            (foot, corner)
        };
        let (top, bottom) = (half(&|y| y), half(&|y| 146.0 - y));
        let body = self.at([256.0, 21.0, 40.0, 104.0]);
        let corner = CornerRadius {
            nw: 16,
            sw: 16,
            ..CornerRadius::ZERO
        };
        self.shadow(body, corner, [-4, 4]);
        self.painter.rect_filled(body, corner, self.glass);
        for (foot, y) in [(&top.0, 21.0), (&bottom.0, 125.0)] {
            let mut mesh = Mesh::default();
            mesh.colored_vertex(point(296.0, y), self.glass);
            for &at in foot {
                mesh.colored_vertex(at, self.glass);
            }
            for at in 1..foot.len() as u32 {
                mesh.add_triangle(0, at, at + 1);
            }
            self.painter.add(Shape::mesh(mesh));
        }
        let mut line = [top.0, top.1].concat();
        line.extend(bottom.1.into_iter().rev().chain(bottom.0.into_iter().rev()));
        self.painter.add(Shape::line(line, self.edge()));
    }
}

/// A desktop with the surface on it.
pub(super) fn surface(
    painter: &Painter,
    area: Rect,
    look: Look,
    dark: bool,
    surface: Surface,
    family: &FontFamily,
) {
    let painter = &painter.with_clip_rect(area.intersect(painter.clip_rect()));
    let glass = if dark {
        Color32::from_rgba_unmultiplied(28, 31, 37, 235)
    } else {
        Color32::from_white_alpha(240)
    };
    let scene = Scene {
        painter,
        area,
        ink: look.text,
        glass,
        dark,
    };
    match surface {
        Surface::Main => {
            scene.wall(Some((vec2(0.22, 0.16), 0.72)));
            scene.strip();
            scene.bars(&[
                ([8.0, 4.0, 4.0, 4.0], 0.28),
                ([17.0, 4.8, 16.0, 2.4], 0.28),
                ([266.0, 4.8, 20.0, 2.4], 0.28),
            ]);
            scene.panel([96.0, 16.0, 104.0, 110.0], [0, 8], true);
            scene.mark(106.0, 29.0, "Σ.", 8.5, family);
            scene.hairline([106.0, 190.0], 81.5);
            scene.bars(&[
                ([148.0, 22.0, 42.0, 8.5], 0.08),
                ([149.5, 23.5, 11.0, 5.5], 0.24),
                ([106.0, 37.0, 22.0, 2.2], 0.22),
                ([106.0, 42.5, 58.0, 7.5], 0.9),
                ([106.0, 53.0, 24.0, 2.6], 0.42),
                ([106.5, 62.5, 4.0, 4.0], 0.9),
                ([113.0, 63.2, 18.0, 2.5], 0.42),
                ([146.0, 63.3, 32.0, 2.4], 0.12),
                ([146.0, 63.3, 24.0, 2.4], 0.78),
                ([182.0, 63.2, 8.0, 2.5], 0.42),
                ([106.5, 71.5, 4.0, 4.0], 0.9),
                ([113.0, 72.2, 15.0, 2.5], 0.42),
                ([146.0, 72.3, 32.0, 2.4], 0.12),
                ([146.0, 72.3, 30.0, 2.4], 0.78),
                ([182.0, 72.2, 8.0, 2.5], 0.42),
                ([106.7, 87.2, 3.6, 3.6], 0.42),
                ([113.0, 87.8, 22.0, 2.4], 0.42),
                ([172.0, 87.8, 18.0, 2.4], 0.22),
                ([106.7, 94.7, 3.6, 3.6], 0.42),
                ([113.0, 95.3, 18.0, 2.4], 0.42),
                ([175.0, 95.3, 15.0, 2.4], 0.22),
                ([106.7, 102.2, 3.6, 3.6], 0.42),
                ([113.0, 102.8, 26.0, 2.4], 0.42),
                ([178.0, 102.8, 12.0, 2.4], 0.22),
                ([106.0, 113.0, 22.0, 6.5], 0.08),
                ([140.0, 115.0, 16.0, 2.5], 0.22),
                ([183.2, 112.9, 6.6, 6.6], 0.08),
            ]);
        }
        Surface::Dock => {
            scene.wall(Some((vec2(0.92, 0.5), 0.62)));
            scene.strip();
            scene.panel([116.0, 18.0, 122.0, 106.0], [-4, 4], true);
            scene.hairline([126.0, 226.0], 64.0);
            scene.round([126.0, 90.0, 47.0, 24.0], 6.0, 0.08);
            scene.round([179.0, 90.0, 47.0, 24.0], 6.0, 0.08);
            scene.bars(&[
                ([126.2, 27.2, 5.6, 5.6], 0.9),
                ([136.0, 28.3, 28.0, 3.2], 0.9),
                ([208.0, 28.5, 18.0, 2.6], 0.22),
                ([126.0, 40.0, 32.0, 2.4], 0.42),
                ([206.0, 40.0, 20.0, 2.4], 0.42),
                ([126.0, 46.5, 100.0, 2.8], 0.12),
                ([126.0, 46.5, 66.0, 2.8], 0.78),
                ([126.0, 55.0, 26.0, 2.2], 0.22),
                ([126.0, 71.0, 36.0, 2.4], 0.42),
                ([126.0, 77.5, 100.0, 2.8], 0.12),
                ([126.0, 77.5, 82.0, 2.8], 0.78),
                ([132.0, 96.0, 16.0, 2.2], 0.22),
                ([132.0, 102.0, 28.0, 4.5], 0.9),
                ([185.0, 96.0, 18.0, 2.2], 0.22),
                ([185.0, 102.0, 24.0, 4.5], 0.9),
            ]);
            scene.dock();
            scene.bars(&[
                ([267.0, 30.0, 18.0, 2.2], 0.22),
                ([265.0, 35.0, 22.0, 3.2], 0.9),
            ]);
            for (y, filled, strength) in
                [(53.0, 0.81, 0.82), (79.0, 0.6, 0.56), (105.0, 0.94, 0.82)]
            {
                scene.ring(y, filled, strength);
            }
        }
        Surface::Tray => {
            scene.wall(None);
            scene.panel([116.0, 14.0, 134.0, 90.0], [0, 6], false);
            scene.mark(128.0, 30.0, "Σ.", 8.5, family);
            scene.bars(&[
                ([128.0, 40.0, 70.0, 8.0], 0.9),
                ([128.0, 52.0, 32.0, 3.0], 0.42),
                ([128.0, 66.0, 108.0, 2.8], 0.12),
                ([128.0, 66.0, 82.0, 2.8], 0.78),
                ([128.0, 78.0, 108.0, 2.8], 0.12),
                ([128.0, 78.0, 58.0, 2.8], 0.78),
            ]);
            let color = if dark {
                Color32::from_rgba_unmultiplied(14, 16, 20, 214)
            } else {
                Color32::from_white_alpha(224)
            };
            let taskbar = scene.at([0.0, 113.0, 296.0, 25.0]);
            painter.rect_filled(taskbar, 0.0, color);
            scene.hairline([0.0, 296.0], 113.0);
            let pill = scene.at([186.0, 117.5, 56.0, 16.0]);
            let line = Stroke::new(0.75, scene.tone(0.2));
            crate::desktop_look::bordered(painter, pill, 5.0, scene.tone(0.1), line);
            scene.mark(194.0, 128.5, "Σ", 9.0, family);
            scene.bars(&[
                ([206.0, 123.5, 26.0, 3.6], 0.9),
                ([252.0, 123.5, 28.0, 3.6], 0.28),
            ]);
        }
    }
}

/// A window of a material over a wallpaper.
pub(super) fn material(painter: &Painter, area: Rect, material: Background) {
    let (from, to, line) = match material {
        Background::Accent => (hex(0x1b2a44), hex(0x315b96), 122),
        Background::Mica => (hex(0x3e4754), hex(0x1f232b), 46),
        _ => (hex(0x4b5563), hex(0x181c24), 56),
    };
    if matches!(material, Background::Accent) {
        let light = vec2(0.22, 0.84);
        fill(painter, area, [8.0; 2], light, |at| {
            let size = area.size() * vec2(0.57, 0.82);
            let part = (at * size).dot(Vec2::splat(1.0)) / (size.x + size.y);
            let wall = if part < 0.52 {
                from.lerp_to_gamma(to, part / 0.52)
            } else {
                to.lerp_to_gamma(hex(0x141c2c), (part - 0.52) / 0.48)
            };
            wall.lerp_to_gamma(hex(0x60a5fa), 0.72 * glow(at, light, 0.576))
        });
    } else {
        gradient(painter, area, [8.0; 2], from, to);
    }
    let shade = match material {
        Background::Accent => Color32::TRANSPARENT,
        Background::Mica => Color32::from_rgba_unmultiplied(42, 46, 54, 209),
        Background::Solid => hex(0x1c1d20),
        _ => Color32::from_rgba_unmultiplied(28, 30, 35, 189),
    };
    let line = Stroke::new(1.0, Color32::from_white_alpha(line));
    let window = area.shrink2(vec2(9.0, 7.0));
    if matches!(material, Background::Accent) {
        let from = Color32::from_white_alpha(61);
        let to = Color32::from_rgba_unmultiplied(20, 26, 38, 97);
        gradient(painter, window, [6.0; 2], from, to);
    }
    crate::desktop_look::bordered(painter, window, 6.0, shade, line);
}

/// A light window, a dark one or half of each.
pub(super) fn theme(painter: &Painter, area: Rect, theme: Choice) {
    let half = |area: Rect, shown: Rect, light: bool| {
        let painter = painter.with_clip_rect(shown.intersect(painter.clip_rect()));
        let (from, to, fill, ink) = if light {
            (hex(0xdce4ee), hex(0xf4f6f9), hex(0xffffff), hex(0x1f1e1c))
        } else {
            (hex(0x272b33), hex(0x121419), hex(0x1c1d20), hex(0xecebe8))
        };
        gradient(&painter, area, [8.0; 2], from, to);
        let window = area.shrink2(vec2(9.0, 8.0));
        let line = Stroke::new(0.75, ink.gamma_multiply(0.16));
        crate::desktop_look::bordered(&painter, window, 5.0, fill, line);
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
