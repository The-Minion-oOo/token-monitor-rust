//! Text made of particles.

use crate::desktop_look::{Look, outline};
use eframe::egui::{Color32, Context, Rect, Ui, Vec2, lerp, pos2, vec2};
use std::f64::consts::TAU;

/// How long the particles take to gather, in seconds.
const GATHER: f64 = 1.8;
/// How many of them have the colour of a tool.
const TINTED: f64 = 0.2;

/// Numbers that are the same for the same seed.
pub(super) struct Random(pub u32);

impl Random {
    pub(super) fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(1 | self.0);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    fn between(&mut self, from: f64, to: f64) -> f64 {
        from + self.next() * (to - from)
    }
}

/// Where text in the middle of an image has ink.
pub(super) struct Mask {
    width: usize,
    ink: Vec<bool>,
}

impl Mask {
    /// The text gets smaller than `size` when it would be wider than `most`.
    pub(super) fn new(
        ctx: &Context,
        text: &str,
        [width, height]: [usize; 2],
        size: f32,
        most: f32,
    ) -> Self {
        let (lines, advance) = outline(ctx, text);
        let scale = size.min(most / advance.max(f32::MIN_POSITIVE));
        let top = lines.iter().flatten().map(|at| at.y).fold(0.0, f32::min);
        let start = pos2(
            (width as f32 - advance * scale) / 2.0,
            (height as f32 - top * scale) / 2.0,
        );
        // Where the outline crosses the middle of each row, and whether it goes down there.
        let mut rows = vec![Vec::new(); height];
        for [from, to] in lines {
            let [from, to] = [from, to].map(|at| start + at.to_vec2() * scale);
            let [first, last] = [from.y.min(to.y), from.y.max(to.y)]
                .map(|y| (y - 0.5).ceil().clamp(0.0, height as f32) as usize);
            for (y, row) in rows.iter_mut().enumerate().take(last).skip(first) {
                let along = (y as f32 + 0.5 - from.y) / (to.y - from.y);
                row.push((lerp(from.x..=to.x, along), to.y > from.y));
            }
        }
        let mut ink = vec![false; width * height];
        for (row, line) in rows.iter_mut().zip(ink.chunks_exact_mut(width.max(1))) {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut turns = 0;
            for pair in row.windows(2) {
                turns += if pair[0].1 { 1 } else { -1 };
                if turns != 0 {
                    let [from, to] = [pair[0].0, pair[1].0]
                        .map(|x| (x - 0.5).ceil().clamp(0.0, width as f32) as usize);
                    line[from..to].fill(true);
                }
            }
        }
        Self { width, ink }
    }

    pub(super) fn on(&self, x: f64, y: f64) -> bool {
        x >= 0.0
            && y >= 0.0
            && (x as usize) < self.width
            && self.ink.get(y as usize * self.width + x as usize) == Some(&true)
    }
}

struct Home {
    at: [f64; 2],
    size: f64,
    alpha: f64,
}

struct Dot {
    home: Home,
    from: [f64; 2],
    sway: f64,
    delay: f64,
    color: Color32,
}

/// The colours that show on a page with this ink. A white one would leave holes in the digits
/// on a light page, a black one on a dark page.
fn visible(colors: impl IntoIterator<Item = Color32>, ink: Color32) -> Vec<Color32> {
    let luma = |color: Color32| {
        let [red, green, blue, _] = color.to_array().map(|part| f32::from(part) / 255.0);
        0.2126 * red + 0.7152 * green + 0.0722 * blue
    };
    let light = luma(ink) < 0.5;
    let shows = |color: &Color32| {
        if light {
            luma(*color) < 0.8
        } else {
            luma(*color) > 0.2
        }
    };
    colors.into_iter().filter(shows).collect()
}

fn deal(ctx: &Context, text: &str, size: Vec2, ink: Color32, tints: &[Color32]) -> Vec<Dot> {
    const FINE: f64 = 4.0;
    let [width, height] = [size.x, size.y].map(f64::from);
    let fine = [width, height].map(|side| (side * FINE) as usize);
    let cap = (height * 0.48).min(68.0);
    let most = width * FINE * 0.86;
    let mask = Mask::new(ctx, text, fine, (cap / 0.71 * FINE) as f32, most as f32);
    let on = |x: f64, y: f64| mask.on(x * FINE, y * FINE);
    let mut random = Random(20_260_101);
    // Smaller digits need finer, denser particles that stray less.
    let scatter = cap / 68.0;
    let grain = 0.6 + 0.4 * scatter;
    let pitch = 1.6 * grain;

    let mut homes = Vec::new();
    for row in 0..(height / (pitch * 0.866)).ceil() as usize {
        for column in 0..(width / pitch).ceil() as usize {
            let x = (column as f64 + (row % 2) as f64 / 2.0 + random.between(-0.4, 0.4)) * pitch;
            let y = (row as f64 * 0.866 + random.between(-0.4, 0.4)) * pitch;
            if !on(x, y) {
                continue;
            }
            // A brighter rim keeps the digits legible at this size.
            let inside =
                on(x - pitch, y) && on(x + pitch, y) && on(x, y - pitch) && on(x, y + pitch);
            let (size, alpha) = if inside {
                (random.between(0.92, 1.45), random.between(0.5, 0.92))
            } else {
                (random.between(1.25, 1.58), 1.0)
            };
            homes.push(Home {
                at: [x, y],
                size: grain * size,
                alpha,
            });
        }
    }
    let settled = homes.len();
    for _ in 0..(settled as f64 * 0.16).ceil() as usize {
        let [x, y] = homes[(random.next() * settled as f64) as usize].at;
        let reach = -(1.0 - random.next() * 0.97).ln() * 34.0 * scatter;
        let (sin, cos) = (random.next() * TAU).sin_cos();
        homes.push(Home {
            at: [x + cos * reach, y + sin * reach * 0.55],
            size: grain * random.between(0.66, 1.26),
            alpha: 0.75 * (-reach / (58.0 * scatter)).exp(),
        });
    }
    let mut dot = |home: Home| {
        let (sin, cos) = (random.next() * TAU).sin_cos();
        let reach = random.between(30.0, 120.0);
        let [x, y] = home.at;
        let middle = height / 2.0;
        let tint = tints.get((random.next() / TINTED * tints.len() as f64) as usize);
        Dot {
            from: [
                x + cos * reach + width * 0.35,
                middle
                    + (y - middle) * 0.5
                    + sin * reach * 0.3
                    + random.between(-0.25, 0.25) * height,
            ],
            sway: random.between(-23.0, 23.0),
            delay: random.next() * 0.22 + x / width * 0.33,
            color: tint.copied().unwrap_or(ink),
            home,
        }
    };
    homes.into_iter().map(&mut dot).collect()
}

/// A year drawn in particles. They gather when it first comes into view, and it is drawn again
/// in place when the theme or the size changes.
#[derive(Default)]
pub(super) struct Picture {
    look: Option<(String, Vec2, Color32)>,
    dots: Vec<Dot>,
    start: Option<f64>,
}

impl Picture {
    pub(super) fn paint<C: IntoIterator<Item = Color32>>(
        &mut self,
        ui: &Ui,
        rect: Rect,
        text: &str,
        tints: impl FnOnce() -> C,
        animated: bool,
    ) {
        let ink = Look::of(ui).text;
        let now = ui.input(|input| input.time);
        let look = (text.to_owned(), rect.size(), ink);
        if self.look.as_ref() != Some(&look) {
            self.start = (self.look.is_none() && animated).then_some(now);
            self.dots = deal(ui, text, rect.size(), ink, &visible(tints(), ink));
            self.look = Some(look);
        }
        let at = self.start.map_or(1.0, |start| (now - start) / GATHER);
        if at < 1.0 {
            ui.ctx().request_repaint();
        } else {
            self.start = None;
        }
        let painter = ui.painter_at(rect);
        let [width, height] = [rect.width(), rect.height()].map(f64::from);
        for dot in &self.dots {
            let travelled = ((at - dot.delay) / 0.45).clamp(0.0, 1.0);
            if travelled == 0.0 {
                continue;
            }
            let near = 1.0 - (1.0 - travelled).powf(3.4);
            let sway = (near * std::f64::consts::PI).sin() * dot.sway;
            let [x, y] =
                [0, 1].map(|axis| dot.from[axis] + (dot.home.at[axis] - dot.from[axis]) * near);
            let (x, y) = (x + sway * 0.3, y + sway);
            // Particles in flight fade towards the edges instead of being cut by them.
            let edge = (x.min(width - x) / 26.0).min(y.min(height - y) / (height * 0.2));
            let edge = edge.clamp(0.0, 1.0);
            let inside = edge * edge * (3.0 - 2.0 * edge);
            let shown = (near * 1.6).min(1.0) * (inside + (1.0 - inside) * near.powi(4));
            painter.circle_filled(
                rect.min + vec2(x as f32, y as f32),
                (dot.home.size / 2.0 * (1.5 - near / 2.0)) as f32,
                dot.color.gamma_multiply((dot.home.alpha * shown) as f32),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, RawInput};

    #[test]
    fn numbers_are_those_of_the_original() {
        let mut random = Random(20_260_101);
        let expected = [0.2559139896184206, 0.5929048631805927, 0.8053383126389235];
        for number in expected {
            assert!((random.next() - number).abs() < 1e-12);
        }
    }

    #[test]
    fn text_has_ink_only_inside_its_outline() {
        let ctx = Context::default();
        crate::desktop_look::install(&ctx, None, &[]);
        let mut output = ctx.run_ui(RawInput::default(), |_| {});
        output.textures_delta.clear();
        let mask = Mask::new(&ctx, "0", [100, 100], 100.0, 90.0);
        let rows: Vec<_> = (0..100)
            .filter(|&y| (0..100).any(|x| mask.on(f64::from(x), f64::from(y))))
            .collect();
        let (top, bottom) = (rows[0], rows[rows.len() - 1]);
        // It stands in the middle, with a hole in it.
        assert!((top + bottom - 99i32).abs() <= 3, "{top} to {bottom}");
        assert!((60..90).contains(&(bottom - top)), "{top} to {bottom}");
        assert!(!mask.on(50.0, 50.0));
        let across = (0..100).filter(|&x| mask.on(f64::from(x), 50.0)).count();
        assert!((10..40).contains(&across), "{across}");
        // Too wide for its room, it gets smaller.
        let mask = Mask::new(&ctx, "0000", [100, 100], 100.0, 90.0);
        assert!((0..100).all(|y| !mask.on(1.0, f64::from(y)) && !mask.on(98.0, f64::from(y))));
    }

    #[test]
    fn a_colour_that_the_page_would_swallow_is_left_out() {
        let [white, black, red] = [
            Color32::WHITE,
            Color32::BLACK,
            Color32::from_rgb(200, 60, 40),
        ];
        assert_eq!(
            visible([white, black, red], Color32::from_gray(20)),
            [black, red]
        );
        assert_eq!(
            visible([white, black, red], Color32::from_gray(230)),
            [white, red]
        );
    }

    #[test]
    fn a_year_gathers_once_and_is_then_drawn_in_place() {
        let ctx = Context::default();
        let mut picture = Picture::default();
        let mut frame = |time: f64, wide: f32, animated: bool| {
            let input = RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(wide, 148.0));
                picture.paint(ui, rect, "2026", || [Color32::RED], animated);
            });
            output.textures_delta.clear();
            let moving = picture.start.is_some();
            (output.shapes.len(), moving)
        };
        assert_eq!(frame(1.0, 300.0, true), (0, true));
        let (some, moving) = frame(1.6, 300.0, true);
        assert!(some > 0 && moving);
        let (all, moving) = frame(3.0, 300.0, true);
        assert!(all > some && !moving);
        let (narrower, moving) = frame(3.1, 200.0, true);
        assert!(narrower > 100 && narrower < all && !moving);
    }
}
