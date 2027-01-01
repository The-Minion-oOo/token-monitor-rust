//! The outlines of the rail, its handle and the card, with smooth edges.

use super::Edge;
use super::geometry::Geometry;
use crate::windows::surface::{Rect, px};
use eframe::egui::Color32;

/// The points around one part of the dock.
pub(super) type Outline = Vec<[f32; 2]>;

/// Lines sampled in each row of pixels.
const SAMPLES: usize = 16;

/// The middle of a cubic curve at this height. Its points go down.
fn curve([a, b, c, d]: [[f32; 2]; 4], y: f32) -> f32 {
    let at = |t: f32, axis: usize| {
        let u = 1.0 - t;
        u * u * u * a[axis]
            + 3.0 * u * u * t * b[axis]
            + 3.0 * u * t * t * c[axis]
            + t * t * t * d[axis]
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..16 {
        let middle = (low + high) / 2.0;
        if at(middle, 1) < y {
            low = middle;
        } else {
            high = middle;
        }
    }
    at(low, 0)
}

/// How far a round corner stays from the side, `y` below its start.
fn corner(radius: f32, y: f32) -> f32 {
    let rest = (radius - y).max(0.0);
    radius - (radius * radius - rest * rest).max(0.0).sqrt()
}

/// Where the rail starts at this height. It grows out of the screen edge on the right.
fn rail([width, height]: [f32; 2], shoulder: f32, radius: f32, y: f32) -> [f32; 2] {
    let y = y.min(height - y);
    let start = if y < shoulder {
        let end = (width * 0.47).max(radius);
        let points = [
            [width, 0.0],
            [width, shoulder * 0.76],
            [width * 0.75, shoulder],
            [end, shoulder],
        ];
        curve(points, y)
    } else {
        corner(radius, y - shoulder)
    };
    [start, width]
}

/// A rail that hangs on no edge, with the cells where they are in one that does.
fn capsule([width, height]: [f32; 2], shoulder: f32, y: f32) -> [f32; 2] {
    let y = y.min(height - y) - shoulder;
    if y < 0.0 {
        return [0.0; 2];
    }
    let radius = (width / 2.0).min(height / 2.0 - shoulder);
    let inset = corner(radius, y);
    [inset, width - inset]
}

/// A card with round corners and a tail to the rail on its right, whose tip is at `tip`.
fn card([width, height]: [f32; 2], radius: f32, tail: [f32; 2], tip: f32, y: f32) -> [f32; 2] {
    let [length, neck] = tail;
    let body = width - length;
    let inset = corner(radius, y.min(height - y));
    let from_tip = (y - tip).abs();
    if from_tip >= neck {
        return [inset, body - inset];
    }
    let points = [
        [body + length - 1.0, 0.0],
        [body + length * 0.5, 1.5],
        [body, neck * 0.4],
        [body, neck],
    ];
    [inset, curve(points, from_tip)]
}

/// The background of the drawn surface, and how much of it is left in glass.
#[derive(Clone, Copy)]
pub(super) struct Tint {
    pub base: Color32,
    pub alpha: f32,
}

impl Tint {
    /// The colours of an opaque pixel as light over the glass, multiplied by their alpha. Over
    /// something in the colour of the background they look as they were drawn.
    fn clear(self, pixel: [u8; 4]) -> [f32; 4] {
        let base = [self.base.b(), self.base.g(), self.base.r()].map(f32::from);
        let [blue, green, red, _] = pixel.map(f32::from);
        let own = [blue, green, red];
        let mut ink = 0.0_f32;
        for (own, base) in own.into_iter().zip(base) {
            let room = if own > base { 255.0 - base } else { base };
            ink = ink.max((own - base).abs() / room.max(1.0));
        }
        let gone = (1.0 - ink.min(1.0)) * (1.0 - self.alpha);
        let [blue, green, red] = std::array::from_fn(|at| (own[at] - base[at] * gone).max(0.0));
        // Windows sends a click through a pixel without any alpha to the app below.
        [blue, green, red, (1.0 - gone).max(1.0 / 255.0)]
    }
}

/// Cuts the drawn surface to its outline and multiplies the colours by their alpha. Returns the
/// points around each part.
pub(super) fn cut(
    pixels: &mut [[u8; 4]],
    geometry: Geometry,
    edge: Edge,
    row: Option<usize>,
    line: Color32,
    tint: Tint,
) -> Vec<Outline> {
    // Everything is cut as for a rail at the side, and turned with it afterwards.
    let (turned, first) = (edge.horizontal(), edge.first());
    let geometry = geometry.turned();
    let Rect { width, height, .. } = geometry.window;
    let mut cover = vec![0.0_f32; pixels.len()];
    let mut outlines = Vec::new();
    let mut fill = |area: Rect, span: &dyn Fn(f32) -> [f32; 2]| {
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for y in 0..area.height {
            let top = area.y + y;
            if !(0..height).contains(&top) {
                continue;
            }
            let spans: [_; SAMPLES] = std::array::from_fn(|sample| {
                let [start, end] = span(y as f32 + (sample as f32 + 0.5) / SAMPLES as f32);
                let (start, end) = (start.max(0.0), end.min(area.width as f32));
                let [start, end] = if first {
                    [area.width as f32 - end, area.width as f32 - start]
                } else {
                    [start, end]
                };
                let start = (area.x as f32 + start).max(0.0);
                [start, (area.x as f32 + end).min(width as f32)]
            });
            let [start, end] = spans[0];
            if start < end {
                let at = top as f32 + 0.5 / SAMPLES as f32;
                left.push([start, at]);
                right.push([end, at]);
            }
            let row = &mut cover[(top * width) as usize..][..width as usize];
            // Only the pixels at the outline differ between the lines.
            let from = spans.iter().fold(0.0, |from, [start, _]| start.max(from));
            let to = spans.iter().fold(width as f32, |to, [_, end]| end.min(to));
            let from = (from.ceil() as usize).min(row.len());
            let to = (to.max(0.0) as usize).max(from);
            for cover in row.iter_mut().take(to).skip(from) {
                *cover += 1.0;
            }
            for [start, end] in spans {
                for x in (start as usize..from).chain(to..end.ceil() as usize) {
                    let part = (x as f32 + 1.0).min(end) - (x as f32).max(start);
                    row[x] += part.max(0.0) / SAMPLES as f32;
                }
            }
        }
        left.extend(right.into_iter().rev());
        outlines.push(left);
    };
    let size = |area: Rect| [area.width as f32, area.height as f32];
    let scaled = |points, dpi| px(points, dpi) as f32;
    let (full, dpi) = (size(geometry.rail), geometry.scales.rail);
    if geometry.floating {
        let shoulder = geometry.shoulder as f32;
        fill(geometry.rail, &|y| capsule(full, shoulder, y));
    } else if geometry.collapsed {
        let radius = scaled(5, dpi).min(full[0]);
        fill(geometry.rail, &|y| rail(full, 0.0, radius, y));
    } else {
        let (shoulder, radius) = (geometry.shoulder as f32, scaled(20, dpi));
        fill(geometry.rail, &|y| rail(full, shoulder, radius, y));
    }
    if let Some(area) = geometry.card {
        let dpi = geometry.scales.card;
        let (radius, neck) = (scaled(18, dpi), scaled(18, dpi));
        let row = geometry.turned().rail_row(row.unwrap_or(0));
        let end = area.height as f32 - radius - neck;
        let tip = ((row.start + row.end) / 2 - area.y) as f32;
        let tip = tip.min(end).max(radius + neck);
        let area = Rect {
            x: area.x - if first { geometry.tail } else { 0 },
            width: area.width + geometry.tail,
            ..area
        };
        let tail = [geometry.tail as f32, neck];
        fill(area, &|y| card(size(area), radius, tail, tip, y));
    }
    let (width, height) = if turned {
        let from =
            |index: usize| index % height as usize * width as usize + index / height as usize;
        cover = (0..cover.len()).map(|index| cover[from(index)]).collect();
        for point in outlines.iter_mut().flatten() {
            point.reverse();
        }
        (height, width)
    } else {
        (width, height)
    };
    let edge_at = [
        [-1, width][usize::from(!first)],
        [-1, height][usize::from(!first)],
    ];
    let [red, green, blue, strength] = line.to_srgba_unmultiplied();
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let alpha = cover[index].min(1.0);
        // Most pixels are far from the outline. These two ways only save time.
        if alpha == 0.0 {
            *pixel = [0; 4];
            continue;
        }
        let (x, y) = (index as i32 % width, index as i32 / width);
        let row = width as usize;
        if (1..width - 1).contains(&x)
            && (1..height - 1).contains(&y)
            && [index, index - 1, index + 1, index - row, index + row]
                .iter()
                .all(|&index| cover[index] >= 1.0)
        {
            if tint.alpha < 1.0 {
                let [blue, green, red, shown] = tint.clear(*pixel);
                *pixel = [blue, green, red, shown * 255.0].map(|part| part.round() as u8);
            } else {
                pixel[3] = 255;
            }
            continue;
        }
        let near = |x: i32, y: i32| {
            // Nothing outlines the side at the screen edge.
            if !geometry.floating && [x, y][usize::from(turned)] == edge_at[usize::from(turned)] {
                alpha
            } else if (0..width).contains(&x) && (0..height).contains(&y) {
                cover[(y * width + x) as usize].min(1.0)
            } else {
                0.0
            }
        };
        let around = [
            near(x - 1, y),
            near(x + 1, y),
            near(x, y - 1),
            near(x, y + 1),
        ];
        let border = alpha - around.into_iter().fold(alpha, f32::min);
        let border = border * f32::from(strength) / 255.0;
        let own = tint.clear(*pixel);
        for (at, ink) in [blue, green, red].into_iter().enumerate() {
            let mixed = own[at] * (alpha - border) + f32::from(ink) * border;
            pixel[at] = mixed.round() as u8;
        }
        pixel[3] = ((own[3] * (alpha - border) + border) * 255.0).round() as u8;
    }
    outlines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rail_flows_into_the_screen_edge_and_the_card_points_at_it() {
        let span = |y| rail([64.0, 300.0], 28.0, 20.0, y);
        assert!(span(0.1)[0] > 60.0 && span(299.9)[0] > 60.0);
        assert!(span(27.9)[0] < 40.0);
        assert!((span(28.0)[0] - 20.0).abs() < 0.5);
        assert_eq!(span(150.0), [0.0, 64.0]);
        let span = |y| capsule([64.0, 300.0], 28.0, y);
        assert_eq!([span(10.0), span(150.0)], [[0.0; 2], [0.0, 64.0]]);
        assert!(span(28.5)[0] > 25.0 && span(271.5)[1] < 39.0);
        let span = |y| card([292.0, 200.0], 18.0, [12.0, 18.0], 60.0, y);
        assert!(span(60.0)[1] > 290.0);
        assert_eq!(span(100.0), [0.0, 280.0]);
        assert!(span(0.0)[0] > 17.0 && span(200.0)[1] < 263.0);
    }

    #[test]
    fn clear_glass_still_takes_the_clicks() {
        let tint = Tint {
            base: Color32::from_rgb(20, 30, 40),
            alpha: 0.0,
        };
        let [colors @ .., alpha] = tint.clear([40, 30, 20, 255]);
        assert_eq!(colors, [0.0; 3]);
        assert_eq!((alpha * 255.0).round(), 1.0);
    }

    #[test]
    fn the_edge_covers_each_pixel_as_much_as_the_outline_does() {
        let work = Rect {
            x: 0,
            y: 0,
            width: 1600,
            height: 900,
        };
        for (edge, dpi) in [(Edge::Right, 96), (Edge::Left, 144)] {
            let dock = Geometry::new(work, edge, dpi, false, &[false, true], None);
            let Rect { width, height, .. } = dock.window;
            let mut pixels = vec![[9; 4]; (width * height) as usize];
            let tint = Tint {
                base: Color32::BLACK,
                alpha: 1.0,
            };
            cut(&mut pixels, dock, edge, None, Color32::TRANSPARENT, tint);
            let size = [width as f32, height as f32];
            let (shoulder, radius) = (dock.shoulder as f32, px(20, dpi) as f32);
            for (index, pixel) in pixels.iter().enumerate() {
                let (x, y) = (index as i32 % width, index as i32 / width);
                let x = if edge.first() { width - 1 - x } else { x };
                let lines = (0..256).map(|line| y as f32 + (line as f32 + 0.5) / 256.0);
                let parts = lines.map(|y| {
                    let [start, _] = rail(size, shoulder, radius, y);
                    (x as f32 + 1.0 - start).clamp(0.0, 1.0)
                });
                let covered = parts.sum::<f32>() / 256.0 * 255.0;
                let off = (f32::from(pixel[3]) - covered).abs();
                assert!(off <= 6.0, "{edge:?} {x} {y}: {} {covered}", pixel[3]);
            }
        }
    }
}
