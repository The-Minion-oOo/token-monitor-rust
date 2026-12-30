//! The surface module for Linux. The windows ask winit for everything else.

#[path = "../surface/shared.rs"]
mod shared;

use super::native::POINT;
use crate::desktop_look::fonts;
use eframe::egui::FontData;
pub(super) use shared::{
    Display, Rect, in_front, place_cursor, px, select_display, set_animations,
};
use shared::{chosen_animations, placed_cursor};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};
use std::sync::{Arc, OnceLock};
use vello_cpu::kurbo::{Affine, BezPath};
use vello_cpu::peniko::Color;
use vello_cpu::{Pixmap, RenderContext, RenderSettings, Resources};

/// For an error before there is any window.
pub(super) fn show_error(message: &str) {
    crate::warn(message);
}

pub(super) fn client_animations_enabled() -> bool {
    chosen_animations().unwrap_or(true)
}

/// The desktop places the windows itself.
pub(super) fn displays() -> Vec<Display> {
    Vec::new()
}

pub(super) fn display_scale(display: &Display) -> Option<eframe::egui::Vec2> {
    Some(eframe::egui::Vec2::splat(display.dpi as f32 / 96.0))
}

pub(super) fn cursor() -> Option<POINT> {
    placed_cursor().map(|(x, y)| POINT { x, y })
}

#[derive(Clone, Copy)]
pub(super) struct Face {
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

/// A face of the app's own text at one size in pixels, for pictures outside of egui.
pub(super) struct Font {
    data: Arc<FontData>,
    size: f32,
    width: f32,
}

impl Font {
    /// Text with grey edges, for pictures with transparency.
    pub fn smooth(height: i32, weight: i32, face: Face) -> Self {
        static FACES: [OnceLock<Arc<FontData>>; 4] = [const { OnceLock::new() }; 4];
        let bold = weight >= 600;
        let kept = &FACES[usize::from(bold) + 2 * usize::from(face.mono)];
        let load = || Arc::new(fonts::plain_face(bold, face.mono));
        Self {
            data: kept.get_or_init(load).clone(),
            size: height as f32,
            width: face.width,
        }
    }

    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.data.bytes(), self.data.index).ok()
    }

    /// The outline of the text from the left of its baseline at 0, and how wide it is.
    fn outline(&self, text: &str) -> Option<(BezPath, f32)> {
        let font = self.font()?;
        let size = Size::new(self.size);
        let widths = font.glyph_metrics(size, LocationRef::default());
        let (letters, outlines) = (font.charmap(), font.outline_glyphs());
        let mut pen = Pen::default();
        for letter in text.chars() {
            let glyph = letters.map(letter).unwrap_or_default();
            if let Some(outline) = outlines.get(glyph) {
                let settings = DrawSettings::unhinted(size, LocationRef::default());
                let _ = outline.draw(settings, &mut pen);
            }
            pen.shift += f64::from(widths.advance_width(glyph).unwrap_or_default());
        }
        let squeeze = Affine::scale_non_uniform(self.width.into(), 1.0);
        Some((squeeze * pen.path, pen.shift as f32 * self.width))
    }

    pub fn measure_width(&self, text: &str) -> Option<i32> {
        Some(self.outline(text)?.1.ceil() as i32)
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
pub(super) fn coverage(font: &Font, text: &str, width: i32, height: i32) -> Option<Vec<u8>> {
    let (wide, high) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
    if wide == 0 || high == 0 {
        return None;
    }
    let metrics = font
        .font()?
        .metrics(Size::new(font.size), LocationRef::default());
    // The line stands in the middle, with its baseline on whole pixels.
    let line = metrics.ascent - metrics.descent;
    let baseline = ((height as f32 - line) / 2.0 + metrics.ascent).round();
    let settings = RenderSettings {
        num_threads: 0,
        ..Default::default()
    };
    let mut canvas = RenderContext::new_with(wide, high, settings);
    canvas.set_paint(Color::WHITE);
    canvas.fill_path(&(Affine::translate((0.0, baseline.into())) * font.outline(text)?.0));
    canvas.flush();
    let mut picture = Pixmap::new(wide, high);
    canvas.render(&mut picture, &mut Resources::new());
    let pixels = picture.data_as_u8_slice().chunks_exact(4);
    Some(pixels.map(|pixel| pixel[3]).collect())
}
