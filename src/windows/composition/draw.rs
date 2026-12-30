//! Draws a composed readout into a picture with transparency.

use super::{Mark, Part, Size, Text, Typeface};
use crate::desktop_look::marks;
use crate::windows::{
    appearance::Palette,
    surface::{Canvas, Face, Font, text},
};
use eframe::egui::{self, Color32};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{HDC, SetBkMode, TRANSPARENT};

/// The colour of text and bars, and how strong they are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::windows) struct Look {
    pub ink: Color32,
    pub strength: f32,
    pub track: f32,
    /// The logos keep their own colors.
    pub artwork: bool,
    /// The light or shade around the logos, and how strong it is.
    pub halo: Option<(Color32, f32)>,
    /// The mark of the app in the corner of each provider's logo.
    pub badge: bool,
    pub palette: Palette,
}

impl Look {
    /// On the app's own card colour.
    pub fn on_card(palette: Palette) -> Self {
        Self {
            ink: palette.text,
            strength: 0.92,
            track: 0.22,
            artwork: false,
            halo: None,
            badge: false,
            palette,
        }
    }

    pub fn badged_card(palette: Palette) -> Self {
        Self {
            badge: true,
            ..Self::on_card(palette)
        }
    }

    pub fn on_bubble(palette: Palette) -> Self {
        let halo = if palette.text.intensity() < 0.5 {
            (Color32::BLACK, 0.58)
        } else {
            (Color32::WHITE, 0.82)
        };
        Self {
            artwork: true,
            halo: Some(halo),
            ..Self::on_card(palette)
        }
    }

    pub fn on_taskbar(palette: Palette, light: bool) -> Self {
        Self {
            ink: if light {
                Color32::BLACK
            } else {
                Color32::WHITE
            },
            strength: 1.0,
            track: 0.32,
            artwork: true,
            halo: None,
            badge: false,
            palette,
        }
    }
}

/// Red, green, blue and alpha for each pixel, from the top row.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::windows) struct Picture {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<[u8; 4]>,
}

impl Picture {
    pub fn new(width: i32, height: i32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        Self {
            width,
            height,
            pixels: vec![[0; 4]; (width * height) as usize],
        }
    }

    fn blend(&mut self, x: i32, y: i32, [r, g, b]: [u8; 3], alpha: f32) {
        if !(0..self.width).contains(&x) || !(0..self.height).contains(&y) || alpha <= 0.0 {
            return;
        }
        let pixel = &mut self.pixels[(y * self.width + x) as usize];
        let below = f32::from(pixel[3]) / 255.0 * (1.0 - alpha);
        let total = alpha + below;
        for (channel, color) in pixel.iter_mut().zip([r, g, b]) {
            let mixed = (f32::from(color) * alpha + f32::from(*channel) * below) / total;
            *channel = mixed.round() as u8;
        }
        pixel[3] = (total * 255.0).round().min(255.0) as u8;
    }

    pub fn put(&mut self, other: &Self, left: i32, top: i32) {
        for (index, &[r, g, b, a]) in other.pixels.iter().enumerate() {
            let (x, y) = (index as i32 % other.width, index as i32 / other.width);
            self.blend(left + x, top + y, [r, g, b], f32::from(a) / 255.0);
        }
    }

    /// A line through these points with round ends and joints.
    pub fn line(&mut self, points: &[[f32; 2]], width: f32, color: Color32, alpha: f32) {
        let reach = width / 2.0 + 1.0;
        let bounds = |axis: usize, limit: i32| {
            let values = points.iter().map(move |point| point[axis]);
            let low = values.clone().fold(f32::INFINITY, f32::min) - reach;
            let high = values.fold(f32::NEG_INFINITY, f32::max) + reach;
            low.floor().max(0.0) as i32..(high.ceil() as i32).min(limit)
        };
        for y in bounds(1, self.height) {
            for x in bounds(0, self.width) {
                let at = [x as f32 + 0.5, y as f32 + 0.5];
                let distance = match points {
                    [point] => (at[0] - point[0]).hypot(at[1] - point[1]),
                    _ => points
                        .windows(2)
                        .map(|ends| to_segment(at, [ends[0], ends[1]]))
                        .fold(f32::INFINITY, f32::min),
                };
                let cover = (width / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
                self.blend(x, y, rgb(color), alpha * cover);
            }
        }
    }

    /// An upright bar.
    pub fn block(&mut self, [left, top, width, height]: [f32; 4], color: Color32, alpha: f32) {
        let share = |at: i32, start: f32, length: f32| {
            let at = at as f32;
            ((at + 1.0).min(start + length) - at.max(start)).clamp(0.0, 1.0)
        };
        for y in top.floor() as i32..(top + height).ceil() as i32 {
            for x in left.floor() as i32..(left + width).ceil() as i32 {
                let cover = share(x, left, width) * share(y, top, height);
                self.blend(x, y, rgb(color), alpha * cover);
            }
        }
    }

    /// A box with round corners.
    pub fn round(&mut self, bounds: [f32; 4], radius: f32, color: Color32, alpha: f32) {
        let [left, top, width, height] = bounds;
        let radius = radius.min(width / 2.0).min(height / 2.0);
        for y in top.floor() as i32..(top + height).ceil() as i32 {
            for x in left.floor() as i32..(left + width).ceil() as i32 {
                let (center_x, center_y) = (x as f32 + 0.5, y as f32 + 0.5);
                // Rounding can put the lower bound past the upper one, which `clamp` rejects.
                let near_x = center_x.max(left + radius).min(left + width - radius);
                let near_y = center_y.max(top + radius).min(top + height - radius);
                let distance = (center_x - near_x).hypot(center_y - near_y);
                let cover = (radius + 0.5 - distance).clamp(0.0, 1.0);
                self.blend(x, y, rgb(color), alpha * cover);
            }
        }
    }

    /// Part of a circle from the top, clockwise. A share of 1 closes it.
    pub fn arc(
        &mut self,
        center: [f32; 2],
        radius: f32,
        share: f32,
        width: f32,
        ink: (Color32, f32),
    ) {
        use std::f32::consts::TAU;
        let end = share.min(1.0) * TAU;
        let ends = [0.0, end].map(|at: f32| [radius * at.sin(), -radius * at.cos()]);
        let reach = width / 2.0 + 0.5;
        for y in 0..self.height {
            for x in 0..self.width {
                let at = [x as f32 + 0.5 - center[0], y as f32 + 0.5 - center[1]];
                let mut distance = (at[0].hypot(at[1]) - radius).abs();
                if distance >= reach {
                    continue;
                }
                if at[0].atan2(-at[1]).rem_euclid(TAU) > end {
                    let gaps = ends.map(|[x, y]| (at[0] - x).hypot(at[1] - y));
                    distance = gaps[0].min(gaps[1]);
                }
                let cover = (reach - distance).clamp(0.0, 1.0);
                self.blend(x, y, rgb(ink.0), ink.1 * cover);
            }
        }
    }

    /// A shape with round ends, filled up to `end`.
    fn pill(&mut self, bounds: [f32; 4], end: f32, color: Color32, alpha: f32) {
        let [left, top, width, height] = bounds;
        let radius = width.min(height) / 2.0;
        for y in top.floor() as i32..(top + height).ceil() as i32 {
            for x in left.floor() as i32..(left + width).min(end).ceil() as i32 {
                let (center_x, center_y) = (x as f32 + 0.5, y as f32 + 0.5);
                // Rounding can put the lower bound past the upper one, which `clamp` rejects.
                let near_x = center_x.max(left + radius).min(left + width - radius);
                let near_y = center_y.max(top + radius).min(top + height - radius);
                let distance = (center_x - near_x).hypot(center_y - near_y);
                let cover = (radius + 0.5 - distance).clamp(0.0, 1.0);
                self.blend(x, y, rgb(color), alpha * cover);
            }
        }
    }

    /// The mark of the app in the lower right corner. Its Σ is cut out of the square, so what
    /// is behind the icon shows through.
    fn badge(&mut self, ink: Color32) {
        let whole = self.height as f32;
        let size = (whole * 0.43).round();
        let border = (whole * 0.045).round().max(1.0);
        let from = whole - size - (border / 2.0).ceil();
        let radius = (size * 0.28).round();
        let at = |x: f32, y: f32| [from + size * x, from + size * y];
        let sigma = [
            at(0.72, 0.27),
            at(0.29, 0.27),
            at(0.56, 0.5),
            at(0.29, 0.73),
            at(0.72, 0.73),
        ];
        let thin = (size * 0.13).max(1.0);
        let first = (from - border).floor().max(0.0) as i32;
        for y in first..self.height {
            for x in first..self.width {
                let place = [x as f32 + 0.5, y as f32 + 0.5];
                let near = place.map(|value| value.clamp(from + radius, from + size - radius));
                let distance = (place[0] - near[0]).hypot(place[1] - near[1]);
                let cover = (radius + border / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
                self.blend(x, y, rgb(ink), cover);
                let line = sigma
                    .windows(2)
                    .map(|ends| to_segment(place, [ends[0], ends[1]]))
                    .fold(f32::INFINITY, f32::min);
                let cut = (thin / 2.0 + 0.5 - line).clamp(0.0, 1.0);
                let alpha = &mut self.pixels[(y * self.width + x) as usize][3];
                *alpha = (f32::from(*alpha) * (1.0 - cut)).round() as u8;
            }
        }
    }

    /// The picture with a soft edge of this color behind it.
    fn with_halo(&self, (color, strength): (Color32, f32)) -> Self {
        let (width, height) = (self.width, self.height);
        let deviation = (height as f32 * 0.1).round().max(2.0) / 2.0;
        let reach = (deviation * 3.0).ceil() as i32;
        let parts: Vec<_> = (-reach..=reach)
            .map(|x| (x, (-((x * x) as f32) / (2.0 * deviation * deviation)).exp()))
            .collect();
        let whole: f32 = parts.iter().map(|(_, part)| part).sum();
        let soften = |cover: &[f32], [dx, dy]: [i32; 2]| -> Vec<f32> {
            let at = |x: i32, y: i32| {
                let inside = (0..width).contains(&x) && (0..height).contains(&y);
                if inside {
                    cover[(y * width + x) as usize]
                } else {
                    0.0
                }
            };
            let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
            let sum = |(x, y)| {
                parts
                    .iter()
                    .map(|(i, part)| part * at(x + i * dx, y + i * dy))
                    .sum::<f32>()
            };
            pixels.map(|place| sum(place) / whole).collect()
        };
        let cover: Vec<_> = self
            .pixels
            .iter()
            .map(|pixel| f32::from(pixel[3]) / 255.0)
            .collect();
        let cover = soften(&soften(&cover, [1, 0]), [0, 1]);
        let mut picture = Self::new(width, height);
        for (index, cover) in cover.into_iter().enumerate() {
            let (x, y) = (index as i32 % width, index as i32 / width);
            picture.blend(x, y, rgb(color), cover * strength);
        }
        picture.put(self, 0, 0);
        picture
    }

    /// The left, top, right and bottom of what can be seen.
    pub fn bounds(&self) -> [i32; 4] {
        let mut bounds = [self.width, self.height, 0, 0];
        for (index, _) in self.pixels.iter().enumerate().filter(|(_, p)| p[3] > 12) {
            let (x, y) = (index as i32 % self.width, index as i32 / self.width);
            let [left, top, right, bottom] = bounds;
            bounds = [left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)];
        }
        bounds
    }

    /// Draws the picture on a plain background.
    pub fn paint(&self, dc: HDC, x: i32, y: i32, background: Color32) {
        let mixed: Vec<[u8; 4]> = self
            .pixels
            .iter()
            .map(|&[r, g, b, a]| {
                let color = Color32::from_rgba_unmultiplied(r, g, b, a);
                let [r, g, b, _] = background.blend(color).to_array();
                [b, g, r, 0]
            })
            .collect();
        crate::windows::surface::pixels(dc, x, y, self.width, &mixed);
    }
}

fn to_segment([x, y]: [f32; 2], [[ax, ay], [bx, by]]: [[f32; 2]; 2]) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let length = (dx * dx + dy * dy).max(f32::EPSILON);
    let along = (((x - ax) * dx + (y - ay) * dy) / length).clamp(0.0, 1.0);
    (x - ax - along * dx).hypot(y - ay - along * dy)
}

fn rgb(color: Color32) -> [u8; 3] {
    [color.r(), color.g(), color.b()]
}

fn scaled(height: i32, share: f32) -> i32 {
    (height as f32 * share).round() as i32
}

/// One line of parts at this height.
pub(in crate::windows) fn picture(parts: &[Part], height: i32, look: Look) -> Option<Picture> {
    let parts: Vec<_> = parts.iter().map(|part| draw(part, height, look)).collect();
    (!parts.is_empty()).then(|| line(&parts.iter().collect::<Vec<_>>(), height))
}

/// The space between two parts. In the tray it is a third of a pixel, which rounds to none.
fn gap(height: i32) -> i32 {
    scaled(height, if height < TALL { 0.023 } else { 0.03 })
}

/// Javis draws a line this tall and makes it smaller for the tray, so what he rounds up to a
/// pixel is less than one there.
const TALL: i32 = 44;

fn beside_text(height: i32) -> i32 {
    scaled(height, 0.045)
}

fn line_width(parts: &[&Picture], height: i32) -> i32 {
    let gaps = gap(height) * (parts.len() as i32 - 1).max(0);
    parts.iter().map(|part| part.width).sum::<i32>() + gaps
}

fn line(parts: &[&Picture], height: i32) -> Picture {
    let mut whole = Picture::new(line_width(parts, height), height);
    let mut x = 0;
    for part in parts {
        whole.put(part, x, 0);
        x += part.width + gap(height);
    }
    whole
}

/// Splits parts over lines no wider than `limit`, if they can be.
fn wrap(parts: &[Picture], height: i32, limit: i32) -> Vec<Vec<&Picture>> {
    let mut lines: Vec<Vec<&Picture>> = Vec::new();
    for part in parts {
        if let Some(line) = lines.last_mut() {
            line.push(part);
            if line_width(line, height) <= limit {
                continue;
            }
            line.pop();
        }
        lines.push(vec![part]);
    }
    lines
}

/// The parts in a square, on up to three lines and as large as they fit.
pub(in crate::windows) fn fit(parts: &[Part], size: i32, look: Look) -> Option<Picture> {
    let size = size.max(1);
    // A logo without anything beside it is as large as the icons of other apps.
    if let [Part::Icon(mark @ (Mark::Tool(_) | Mark::Usage(_)))] = parts {
        return Some(icon(*mark, size, 1.0, look));
    }
    let at = |height| -> Vec<_> { parts.iter().map(|part| draw(part, height, look)).collect() };
    let mut best = None;
    for height in (4.min(size)..=size).rev() {
        let drawn = at(height);
        let lines = wrap(&drawn, height, size);
        let widest = lines.iter().map(|parts| line_width(parts, height)).max()?;
        let fits = widest <= size && lines.len() <= 3 && lines.len() as i32 * height <= size;
        if fits || height == 4.min(size) {
            let lines: Vec<_> = lines.iter().map(|parts| line(parts, height)).collect();
            best = Some((height, lines));
            break;
        }
    }
    let (height, lines) = best?;
    let mut whole = Picture::new(size, size);
    let mut y = (size - height * lines.len() as i32) / 2;
    for line in lines {
        whole.put(&line, (size - line.width).max(0) / 2, y.max(0));
        y += height;
    }
    Some(whole)
}

fn draw(part: &Part, height: i32, look: Look) -> Picture {
    match part {
        Part::Icon(mark) => icon(*mark, height, BESIDE, look),
        Part::Bars { icon, rows } => bars(*icon, rows, height, look),
        Part::Text(content, typeface) => {
            let pad = beside_text(height);
            let font = font(scaled(height, 0.68).max(1), 500, *typeface);
            let mut picture = Picture::new(width(&font, content) + 2 * pad, height);
            letters(&mut picture, &font, content, pad, 0, look);
            picture
        }
        Part::Stack {
            icon: mark,
            rows,
            typeface,
            right,
        } => {
            let size = scaled(height, 0.43).max(8).min((height / 2).max(1));
            let font = font(size, 600, *typeface);
            let start = mark.map_or(0, |_| height + scaled(height, 0.08).max(2));
            let widths = rows.each_ref().map(|row| width(&font, row));
            let widest = widths[0].max(widths[1]);
            let mut picture = Picture::new(start + widest, height);
            if let Some(mark) = mark {
                picture.put(&icon(*mark, height, BESIDE, look), 0, 0);
            }
            for ((row, width), center) in rows.iter().zip(widths).zip([0.28, 0.72]) {
                let x = start + if *right { widest - width } else { 0 };
                letters(
                    &mut picture,
                    &font,
                    row,
                    x,
                    scaled(height, center - 0.5),
                    look,
                );
            }
            picture
        }
        Part::Space(size) => Picture::new(space(height, *size, [0.07, 0.14, 0.27]), height),
        Part::Dot(size) => {
            let mut picture = Picture::new(space(height, *size, [0.18, 0.24, 0.34]), height);
            let side = (height as f32 * 0.11).max(1.0);
            let left = (picture.width as f32 - side) / 2.0;
            let bounds = [left, (height as f32 - side) / 2.0, side, side];
            picture.pill(bounds, f32::INFINITY, look.ink, look.strength);
            picture
        }
    }
}

fn space(height: i32, size: Size, shares: [f32; 3]) -> i32 {
    let share = match size {
        Size::Narrow => shares[0],
        Size::Regular => shares[1],
        Size::Wide => shares[2],
    };
    scaled(height, share).max(1)
}

fn bars(mark: Option<Mark>, rows: &[Option<f64>], height: i32, look: Look) -> Picture {
    let start = height + scaled(height, 0.14);
    let width = (scaled(height, 2.06) - start).max(1);
    let start = mark.map_or(0, |_| start);
    let mut picture = Picture::new(start + width, height);
    if let Some(mark) = mark {
        picture.put(&icon(mark, height, BESIDE, look), 0, 0);
    }
    let thick = scaled(height, 0.24).max(1);
    let gap = scaled(height, 0.13).max(1);
    let count = rows.len() as i32;
    let mut y = (height - thick * count - gap * (count - 1)) / 2;
    for row in rows {
        let bounds = [start, y, width, thick].map(|value| value as f32);
        picture.pill(bounds, f32::INFINITY, look.ink, look.track);
        if let Some(percent) = row.filter(|percent| *percent > 0.0) {
            let filled = (f64::from(width) * percent / 100.0).round().max(1.0) as i32;
            picture.pill(bounds, (start + filled) as f32, look.ink, look.strength);
        }
        y += thick + gap;
    }
    picture
}

/// How much of its square a logo takes beside bars or text.
const BESIDE: f32 = 0.78;

/// The mark of the app or a provider, whose logo takes up `share` of the square.
fn icon(mark: Mark, height: i32, share: f32, look: Look) -> Picture {
    let (tray, color) = match mark {
        Mark::App => {
            // Its tile and its own colors go with the taskbar or the card.
            let own = Look {
                ink: Color32::WHITE,
                artwork: true,
                ..look
            };
            let app = shape(
                marks::app(height as f32, look.ink.intensity() < 0.5),
                height,
                own,
            );
            return look
                .halo
                .map_or_else(|| (*app).clone(), |halo| app.with_halo(halo));
        }
        Mark::Tool(provider) => (
            marks::Mark::Tray(provider.entry().id),
            provider.color(look.palette),
        ),
        Mark::Usage(tool) => (marks::Mark::Tool(tool), look.palette.vendor(tool.id())),
    };
    let logo = match tray.logo() {
        Ok(logo) => logo,
        Err(first) => return letter(first, height, color, look),
    };
    // Claude Code's wide one has the room it needs.
    let share = if logo.0 == "tray-claude" { 1.0 } else { share };
    let share = if look.badge { share * 0.86 } else { share };
    let logo = shape(logo, scaled(height, share * side(logo, look)).max(1), look);
    let [left, top, right, bottom] = logo.bounds();
    let mut picture = Picture::new(height, height);
    let middle = |start: i32, end: i32| (height - start - end).div_euclid(2);
    picture.put(&logo, middle(left, right), middle(top, bottom));
    if look.badge {
        picture.badge(look.ink);
    }
    match look.halo {
        Some(halo) => picture.with_halo(halo),
        None => picture,
    }
}

/// The colors of Antigravity's logo in eighths of its square. Between them they blend, as in
/// the original, where they are blurred.
const ANTIGRAVITY: [[u32; 8]; 8] = [
    [
        0xabd646, 0xc7d63e, 0xd1c733, 0xe19f2d, 0xf16834, 0xf9483a, 0xfc413d, 0xfc413d,
    ],
    [
        0xacd94d, 0xb5d64b, 0xa5c54f, 0xa9a254, 0xcd714f, 0xec5046, 0xf7433f, 0xfb413d,
    ],
    [
        0x8ed257, 0x8bcb62, 0x6db77d, 0x629c98, 0x877d96, 0xbe6276, 0xe2505a, 0xf14749,
    ],
    [
        0x58c26d, 0x56b68a, 0x44a1b6, 0x3c90d9, 0x4e84dd, 0x7c79c2, 0xac6c9f, 0xc95f7f,
    ],
    [
        0x2daf8f, 0x349fba, 0x3490e2, 0x3288f6, 0x3887f9, 0x4e87f1, 0x7184de, 0x907ec8,
    ],
    [
        0x209eb4, 0x2c90df, 0x3088f7, 0x3186fd, 0x3386ff, 0x3b88fd, 0x4b8af8, 0x618bf0,
    ],
    [
        0x2691d8, 0x2d89f4, 0x3085fc, 0x3186ff, 0x3186ff, 0x3386ff, 0x3988ff, 0x438afb,
    ],
    [
        0x2d88f2, 0x3086fb, 0x3185ff, 0x3186ff, 0x3186ff, 0x3186ff, 0x3286ff, 0x3486fd,
    ],
];

/// The color at a place in the logo, both from 0 to 1.
fn antigravity([x, y]: [f32; 2]) -> [u8; 3] {
    let [x, y] = [x, y].map(|at| (at * 8.0 - 0.5).clamp(0.0, 7.0));
    let (left, top) = (x as usize, y as usize);
    let (right, bottom) = ((left + 1).min(7), (top + 1).min(7));
    std::array::from_fn(|channel| {
        let at = |row: usize, column: usize| {
            let color = ANTIGRAVITY[row][column] >> (16 - 8 * channel);
            (color & 0xff) as f32
        };
        let along = |row| egui::lerp(at(row, left)..=at(row, right), x.fract());
        egui::lerp(along(top)..=along(bottom), y.fract()).round() as u8
    })
}

/// How much larger than its shape a logo is, since the room around it differs. Each logo is
/// measured once.
pub(super) fn side(logo: marks::Logo, look: Look) -> f32 {
    const MEASURED: i32 = 96;
    thread_local! {
        static SIDES: RefCell<HashMap<&'static str, f32>> = RefCell::default();
    }
    SIDES.with_borrow_mut(|known| {
        *known.entry(logo.0).or_insert_with(|| {
            let [left, top, right, bottom] = shape(logo, MEASURED, look).bounds();
            MEASURED as f32 / (right - left).max(bottom - top).max(1) as f32
        })
    })
}

/// The logo of a tool or a provider in the color of text, or its first letter.
pub(in crate::windows) fn logo(mark: marks::Mark<'_>, size: i32, palette: Palette) -> Rc<Picture> {
    let look = Look::on_card(palette);
    match mark.logo() {
        Ok(logo) => shape(logo, size, look),
        Err(first) => letter(first, size, look.ink, look).into(),
    }
}

/// The arrow of a refresh button.
pub(in crate::windows) fn refresh(size: i32, ink: Color32, palette: Palette) -> Rc<Picture> {
    const ARROW: marks::Logo = (
        "refresh",
        r#"<svg viewBox="1 .9 22.14 22.14" fill="none" stroke="currentColor"><path stroke-width="3" d="M18.75 6.02A8.6 8.6 0 1 1 9.46 4.17"/><path stroke-width="2.6" d="M9.46 11.08V2.76H1"/></svg>"#,
    );
    let look = Look {
        ink,
        ..Look::on_card(palette)
    };
    shape(ARROW, size, look)
}

/// A logo, drawn once for each size and color.
pub(super) fn shape(logo: marks::Logo, size: i32, look: Look) -> Rc<Picture> {
    const KEPT: usize = 64;
    type Key = (&'static str, i32, Color32, bool);
    thread_local! {
        static SHAPES: RefCell<HashMap<Key, Rc<Picture>>> = RefCell::default();
    }
    let key = (logo.0, size, look.ink, look.artwork);
    SHAPES.with_borrow_mut(|known| {
        if known.len() >= KEPT && !known.contains_key(&key) {
            known.clear();
        }
        let drawn = || rasterize(logo, size, look).into();
        known.entry(key).or_insert_with(drawn).clone()
    })
}

fn rasterize(logo: marks::Logo, size: i32, look: Look) -> Picture {
    let mut picture = Picture::new(size, size);
    let bytes = marks::pixels(logo, picture.width as u16, look.ink, look.artwork);
    for (pixel, &[r, g, b, a]) in picture.pixels.iter_mut().zip(bytes.as_chunks().0) {
        *pixel = Color32::from_rgba_premultiplied(r, g, b, a).to_srgba_unmultiplied();
    }
    if logo.0 == "antigravity" && look.artwork {
        for (index, pixel) in picture.pixels.iter_mut().enumerate() {
            let place = [index as i32 % size, index as i32 / size];
            let [r, g, b] = antigravity(place.map(|at| (at as f32 + 0.5) / size as f32));
            *pixel = [r, g, b, pixel[3]];
        }
    }
    picture
}

fn letter(first: char, height: i32, ink: Color32, look: Look) -> Picture {
    let mut picture = Picture::new(height, height);
    let font = font(scaled(height, 0.8).max(1), 700, Typeface::Normal);
    let letter = Text::known(first);
    let x = (height - width(&font, &letter)) / 2;
    let look = Look {
        ink,
        strength: 1.0,
        ..look
    };
    letters(&mut picture, &font, &letter, x, 0, look);
    picture
}

fn font(size: i32, weight: i32, typeface: Typeface) -> Font {
    let (weight, face) = match typeface {
        Typeface::Normal => (weight, Face::plain(1.0)),
        Typeface::Condensed => (weight, Face::plain(0.86)),
        Typeface::MenuBar => (700, Face::plain(0.92)),
        Typeface::Mono => (600, Face::mono()),
    };
    Font::smooth(size, weight, face)
}

fn width(font: &Font, content: &Text) -> i32 {
    font.measure_width(&content.text).unwrap_or(0).max(1)
}

/// Draws white on black, then uses the brightness as coverage.
fn letters(picture: &mut Picture, font: &Font, content: &Text, x: i32, y: i32, look: Look) {
    let width = width(font, content) + 2;
    let height = picture.height;
    let Some(canvas) = Canvas::new(width, height) else {
        return;
    };
    let bounds = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    unsafe { SetBkMode(canvas.dc, TRANSPARENT as i32) };
    text(
        canvas.dc,
        font,
        bounds,
        &content.text,
        Color32::WHITE,
        false,
    );
    let strength = if content.known {
        look.strength
    } else {
        look.track
    };
    for (index, pixel) in canvas.pixels().as_chunks::<4>().0.iter().enumerate() {
        let (left, top) = (index as i32 % width, index as i32 / width);
        let cover = f32::from(pixel[1]) / 255.0;
        picture.blend(x + left, y + top, rgb(look.ink), cover * strength);
    }
}
