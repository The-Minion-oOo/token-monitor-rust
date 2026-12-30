//! Draws the pictures of the dock, the bubble and the tray in memory, as GDI does it on Windows.

use super::shared::Rect;
use crate::desktop_look::fonts;
use eframe::egui::{Color32, FontData};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use vello_cpu::kurbo::{Affine, BezPath};
use vello_cpu::peniko::Color;
use vello_cpu::{Pixmap, RenderContext, RenderSettings, Resources};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[allow(clippy::upper_case_acronyms)]
pub(in crate::windows) struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RECT {
    fn within(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

pub(in crate::windows) fn rect(bounds: Rect) -> RECT {
    RECT {
        left: bounds.x,
        top: bounds.y,
        right: bounds.x + bounds.width,
        bottom: bounds.y + bounds.height,
    }
}

/// The number of a picture on this thread that is being drawn.
#[derive(Clone, Copy, Debug)]
#[allow(clippy::upper_case_acronyms)]
pub(in crate::windows) struct HDC(u64);

struct Surface {
    width: i32,
    /// Blue, green, red and a byte that drawing leaves alone.
    pixels: Vec<[u8; 4]>,
    clip: RECT,
}

thread_local! {
    static SURFACES: RefCell<(u64, HashMap<u64, Surface>)> = RefCell::default();
}

fn with<R>(dc: HDC, draw: impl FnOnce(&mut Surface) -> R) -> Option<R> {
    SURFACES.with_borrow_mut(|(_, surfaces)| surfaces.get_mut(&dc.0).map(draw))
}

impl Surface {
    /// Changes every pixel of `area` that may be drawn on, from its place inside the area.
    fn each(&mut self, area: RECT, mut change: impl FnMut(&mut [u8; 4], i32, i32)) {
        let seen = area.within(self.clip);
        for y in seen.top..seen.bottom {
            for x in seen.left..seen.right {
                let pixel = &mut self.pixels[(y * self.width + x) as usize];
                change(pixel, x - area.left, y - area.top);
            }
        }
    }
}

/// A picture in memory.
pub(in crate::windows) struct Canvas {
    dc: HDC,
    pub(super) width: i32,
    pub(super) height: i32,
    pixels: Vec<[u8; 4]>,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let surface = Surface {
            width,
            pixels: vec![[0; 4]; width as usize * height as usize],
            clip: RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            },
        };
        let dc = SURFACES.with_borrow_mut(|(next, surfaces)| {
            *next += 1;
            surfaces.insert(*next, surface);
            HDC(*next)
        });
        Some(Self {
            dc,
            width,
            height,
            pixels: Vec::new(),
        })
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    /// The finished picture, to change before it goes to a window with transparency.
    pub fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
        if let Some(drawn) = with(self.dc, |surface| std::mem::take(&mut surface.pixels))
            && !drawn.is_empty()
        {
            self.pixels = drawn;
        }
        &mut self.pixels
    }

    /// Makes the picture opaque, up to round corners of this diameter.
    pub(super) fn round_off(&mut self, diameter: i32) {
        let (width, height) = (self.width, self.height);
        for (index, pixel) in self.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (index as i32 % width, index as i32 / width);
            let cover = corner(x, y, width, height, diameter);
            let part = |part: u8| (f32::from(part) * cover).round() as u8;
            *pixel = [part(pixel[0]), part(pixel[1]), part(pixel[2]), part(255)];
        }
    }
}

/// A shape in white, with its alpha.
fn white(shape: &BezPath, width: u16, height: u16) -> Pixmap {
    // One thread. The default can start a pool for each text.
    let settings = RenderSettings {
        num_threads: 0,
        ..Default::default()
    };
    let mut canvas = RenderContext::new_with(width, height, settings);
    canvas.set_paint(Color::WHITE);
    canvas.fill_path(shape);
    canvas.flush();
    let mut picture = Pixmap::new(width, height);
    canvas.render(&mut picture, &mut Resources::new());
    picture
}

/// These outlines as one white picture.
#[cfg(target_os = "macos")]
pub(in crate::windows) fn shapes(
    outlines: &[Vec<[f32; 2]>],
    width: i32,
    height: i32,
) -> Option<Vec<[u8; 4]>> {
    let (wide, high) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
    if wide == 0 || high == 0 {
        return None;
    }
    let mut shape = BezPath::new();
    for outline in outlines {
        let mut points = outline.iter().map(|&[x, y]| (f64::from(x), f64::from(y)));
        if let Some(first) = points.next() {
            shape.move_to(first);
            points.for_each(|point| shape.line_to(point));
            shape.close_path();
        }
    }
    let drawn = white(&shape, wide, high);
    let (pixels, _) = drawn.data_as_u8_slice().as_chunks::<4>();
    Some(pixels.to_vec())
}

/// How much of a pixel is inside a rectangle with round corners.
fn corner(x: i32, y: i32, width: i32, height: i32, diameter: i32) -> f32 {
    if diameter <= 0 {
        return 1.0;
    }
    let radius = diameter as f32 / 2.0;
    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
    let (width, height) = (width as f32, height as f32);
    let beyond = |at: f32, length: f32| (radius - at).max(at - (length - radius)).max(0.0);
    let (across, down) = (beyond(x, width), beyond(y, height));
    (radius - across.hypot(down) + 0.5).clamp(0.0, 1.0)
}

impl Drop for Canvas {
    fn drop(&mut self) {
        let dc = self.dc;
        let _ = SURFACES.try_with(|surfaces| surfaces.borrow_mut().1.remove(&dc.0));
    }
}

pub(in crate::windows) fn fill(dc: HDC, bounds: RECT, color: Color32) {
    let [r, g, b, _] = color.to_array();
    with(dc, |surface| {
        surface.each(bounds, |pixel, _, _| {
            pixel[..3].copy_from_slice(&[b, g, r]);
        });
    });
}

/// Copies blue, green, red and unused bytes to the picture.
pub(in crate::windows) fn pixels(dc: HDC, x: i32, y: i32, width: i32, pixels: &[[u8; 4]]) {
    let area = RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + pixels.len() as i32 / width.max(1),
    };
    with(dc, |surface| {
        surface.each(area, |pixel, x, y| {
            pixel[..3].copy_from_slice(&pixels[(y * width + x) as usize][..3]);
        });
    });
}

/// Limits what is drawn until this is dropped.
pub(in crate::windows) struct Clip(HDC, RECT);

pub(in crate::windows) fn clip(dc: HDC) -> Clip {
    Clip(dc, with(dc, |surface| surface.clip).unwrap_or_default())
}

impl Clip {
    pub fn to(&self, area: RECT) {
        with(self.0, |surface| surface.clip = area.within(surface.clip));
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        with(self.0, |surface| surface.clip = self.1);
    }
}

#[derive(Clone, Copy)]
pub(in crate::windows) struct Face {
    mono: bool,
    width: f32,
}

impl Face {
    pub fn plain(width: f32) -> Self {
        Self { mono: false, width }
    }

    pub fn mono() -> Self {
        Self {
            mono: true,
            width: 1.0,
        }
    }
}

/// A face of the app's own text at one size in pixels.
pub(in crate::windows) struct Font {
    data: Arc<FontData>,
    /// Tells the kept pictures of texts apart: the face, the size, the width and the spacing.
    key: (usize, i32, u32, i32),
}

impl Font {
    pub fn new(height: i32, weight: i32) -> Self {
        Self::smooth(height, weight, Face::plain(1.0))
    }

    /// The text of the app's pages.
    pub fn mono(height: i32, weight: i32) -> Self {
        Self::smooth(height, weight, Face::mono())
    }

    pub fn smooth(height: i32, weight: i32, face: Face) -> Self {
        static FACES: [OnceLock<Arc<FontData>>; 4] = [const { OnceLock::new() }; 4];
        let bold = weight >= 600;
        let index = usize::from(bold) + 2 * usize::from(face.mono);
        let load = || Arc::new(fonts::plain_face(bold, face.mono));
        Self {
            data: FACES[index].get_or_init(load).clone(),
            key: (index, height, face.width.to_bits(), 0),
        }
    }

    /// `spacing` is in pixels between the letters, less than zero for closer ones.
    pub fn spaced(mut self, spacing: i32) -> Self {
        self.key.3 = spacing;
        self
    }

    fn size(&self) -> Size {
        Size::new(self.key.1 as f32)
    }

    fn squeeze(&self) -> f32 {
        f32::from_bits(self.key.2)
    }

    /// Adds a letter to the pen, from the first font that has it. Returns how wide it is.
    fn letter(&self, letter: char, pen: &mut Pen) -> f32 {
        let own = self.data.clone();
        let mut fonts = std::iter::once(own).chain(fonts::others_with(letter));
        let mut draw = |data: &FontData, last: bool| {
            let font = FontRef::from_index(data.bytes(), data.index).ok()?;
            let glyph = match font.charmap().map(letter) {
                Some(glyph) => glyph,
                None if last => GlyphId::NOTDEF,
                None => return None,
            };
            let settings = DrawSettings::unhinted(self.size(), LocationRef::default());
            if let Some(outline) = font.outline_glyphs().get(glyph) {
                let _ = outline.draw(settings, pen);
            }
            let widths = font.glyph_metrics(self.size(), LocationRef::default());
            widths.advance_width(glyph)
        };
        let found = fonts.find_map(|data| draw(&data, false));
        found.or_else(|| draw(&self.data, true)).unwrap_or_default()
    }

    /// The outline of the text from the left of its baseline at 0, and how wide it is.
    fn outline(&self, text: &str) -> (BezPath, f32) {
        let mut pen = Pen::default();
        for letter in text.chars() {
            let wide = self.letter(letter, &mut pen);
            pen.shift += f64::from(wide) + f64::from(self.key.3) / f64::from(self.squeeze());
        }
        let squeeze = self.squeeze();
        let path = Affine::scale_non_uniform(squeeze.into(), 1.0) * pen.path;
        (path, pen.shift as f32 * squeeze)
    }

    pub fn measure_width(&self, text: &str) -> Option<i32> {
        Some(self.outline(text).1.ceil() as i32)
    }

    pub fn glyph_widths(&self, _dc: HDC, label: &str) -> Option<Vec<(char, i32)>> {
        let widths = label.chars().map(|glyph| {
            let width = self.letter(glyph, &mut Pen::default()) * self.squeeze();
            (glyph, width.round() as i32)
        });
        Some(widths.collect())
    }

    /// How far the baseline is below the top of a line of this height, on whole pixels.
    fn baseline(&self, height: i32) -> f64 {
        let font = FontRef::from_index(self.data.bytes(), self.data.index);
        let line = font.map(|font| font.metrics(self.size(), LocationRef::default()));
        let (up, down) = line.map_or((0.0, 0.0), |line| (line.ascent, -line.descent));
        f64::from(((height as f32 - up - down) / 2.0 + up).round())
    }
}

#[derive(Default)]
struct Pen {
    path: BezPath,
    shift: f64,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> (f64, f64) {
        (self.shift + f64::from(x), -f64::from(y))
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.at(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.at(x, y));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.path.quad_to(self.at(cx, cy), self.at(x, y));
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (a, b, to) = (self.at(ax, ay), self.at(bx, by), self.at(x, y));
        self.path.curve_to(a, b, to);
    }

    fn close(&mut self) {
        self.path.close_path();
    }
}

/// How much of each pixel the text covers, from the left in the middle of `height`.
pub(in crate::windows) fn coverage(
    font: &Font,
    text: &str,
    width: i32,
    height: i32,
) -> Option<Vec<u8>> {
    let (wide, high) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
    if wide == 0 || high == 0 {
        return None;
    }
    let path = Affine::translate((0.0, font.baseline(height))) * font.outline(text).0;
    let drawn = white(&path, wide, high);
    let pixels = drawn.data_as_u8_slice().chunks_exact(4);
    Some(pixels.map(|pixel| pixel[3]).collect())
}

type Kept = HashMap<((usize, i32, u32, i32), String, [i32; 2]), Rc<Vec<u8>>>;

thread_local! {
    /// The texts of the last pictures. Most frames of a dock move only a ring.
    static TEXTS: RefCell<Kept> = RefCell::default();
}

fn kept_coverage(font: &Font, text: &str, width: i32, height: i32) -> Option<Rc<Vec<u8>>> {
    const MOST: usize = 256;
    let key = (font.key, text.to_owned(), [width, height]);
    if let Some(known) = TEXTS.with_borrow(|texts| texts.get(&key).cloned()) {
        return Some(known);
    }
    let drawn = Rc::new(coverage(font, text, width, height)?);
    TEXTS.with_borrow_mut(|texts| {
        if texts.len() >= MOST {
            texts.clear();
        }
        texts.insert(key, drawn.clone());
    });
    Some(drawn)
}

/// The text, or as much of it as fits with dots at its end.
fn fitting(font: &Font, text: &str, room: i32) -> String {
    let fits = |text: &str| font.outline(text).1 <= room as f32 + 0.5;
    if fits(text) {
        return text.to_owned();
    }
    let mut ends = text.char_indices().map(|(at, _)| at).rev();
    let cut = ends.find_map(|end| {
        let cut = format!("{}…", &text[..end]);
        fits(&cut).then_some(cut)
    });
    cut.unwrap_or_default()
}

pub(in crate::windows) fn text(
    dc: HDC,
    font: &Font,
    bounds: RECT,
    label: &str,
    color: Color32,
    center: bool,
) {
    let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    let seen = with(dc, |surface| bounds.within(surface.clip));
    let seen = seen.filter(|seen| seen.left < seen.right && seen.top < seen.bottom);
    if label.is_empty() || seen.is_none() {
        return;
    }
    let label = fitting(font, label, width);
    let taken = (font.outline(&label).1.ceil() as i32 + 2).min(width);
    let Some(covers) = kept_coverage(font, &label, taken, height) else {
        return;
    };
    let left = bounds.left + if center { (width - taken + 2) / 2 } else { 0 };
    let area = RECT {
        left,
        right: left + taken,
        ..bounds
    };
    let [r, g, b, _] = color.to_array();
    with(dc, |surface| {
        surface.each(area, |pixel, x, y| {
            let cover = u32::from(covers[(y * taken + x) as usize]);
            for (part, ink) in pixel.iter_mut().zip([b, g, r]) {
                let mixed = u32::from(ink) * cover + u32::from(*part) * (255 - cover);
                *part = ((mixed + 127) / 255) as u8;
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_cut_and_the_middle_is_whole() {
        assert_eq!(corner(0, 0, 40, 20, 12), 0.0);
        assert_eq!(corner(20, 10, 40, 20, 12), 1.0);
        assert_eq!(corner(39, 19, 40, 20, 12), 0.0);
        assert_eq!(corner(0, 0, 40, 20, 0), 1.0);
    }

    fn whole(width: i32, height: i32) -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }

    #[test]
    fn what_is_drawn_stays_inside_the_clip_and_the_picture() {
        let mut canvas = Canvas::new(8, 4).unwrap();
        let dc = canvas.dc();
        fill(dc, whole(100, 100), Color32::from_rgb(1, 2, 3));
        {
            let clip = clip(dc);
            clip.to(whole(2, 2));
            fill(dc, whole(8, 4), Color32::WHITE);
        }
        pixels(dc, 7, 3, 2, &[[9, 9, 9, 0]; 4]);
        let drawn = canvas.pixels_mut();
        assert_eq!(drawn.iter().filter(|pixel| pixel[0] == 255).count(), 4);
        assert_eq!((drawn[2], drawn[31]), ([3, 2, 1, 0], [9, 9, 9, 0]));
        assert!(Canvas::new(0, 4).is_none());
    }

    #[test]
    fn a_text_fits_its_room_and_stands_where_it_should() {
        let font = Font::new(16, 400);
        let wide = font.measure_width("A longer label").unwrap();
        assert!(fitting(&font, "A longer label", wide) == "A longer label");
        let cut = fitting(&font, "A longer label", wide / 2);
        assert!(cut.ends_with('…') && font.measure_width(&cut).unwrap() <= wide / 2 + 1);

        let inked = |center| {
            let mut canvas = Canvas::new(100, 20).unwrap();
            text(
                canvas.dc(),
                &font,
                whole(100, 20),
                "II",
                Color32::WHITE,
                center,
            );
            let drawn = canvas.pixels_mut();
            let columns = (0..100).filter(|x| (0..20).any(|y| drawn[y * 100 + x][0] > 40));
            let columns: Vec<_> = columns.collect();
            (columns[0], columns[columns.len() - 1])
        };
        assert!(inked(false).1 < 30);
        let (left, right) = inked(true);
        assert!(left.abs_diff(99 - right) <= 3, "{left} to {right}");
        assert!(font.measure_width("한국어").unwrap() > 20);
        let spaced = Font::new(16, 400).spaced(-2);
        assert!(spaced.measure_width("1234") < font.measure_width("1234"));
    }
}
