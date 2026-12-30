//! The picture people keep: the eclipse of the last chapter with a few figures, in three
//! formats. It never carries project names, session titles or what was paid. What the usage
//! cost is there unless its owner takes it off.

use super::bar::{HEIGHT, LABEL, strip};
use super::caption::{Dress, Room, button, button_size, cut};
use super::engine::{Canvas, From, Still};
use super::page::{Film, Page, keep_arrows, legible};
use super::stage;
use super::story::Story;
use super::video;
use crate::desktop_locale::{Text, phrase, text};
use crate::desktop_look::{Look, bold_font, font, icons, mark_font, paint, rows};
use crate::recap::Range;
use crate::recap::formations::{Beat, Env, Palette, Particles, form};
use crate::windows::{atomic_file, file_picker};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Color32, ColorImage, Context, FontFamily, FontId, Galley, RawInput, Rect, Role, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use image::codecs::png::PngEncoder;
use image::imageops::{FilterType, resize};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

const PREVIEW: f32 = 118.0;
/// The preview is made a little larger than it is shown.
const PREVIEW_SCALE: f64 = 0.35;
/// How long a button says that it is done, in seconds.
const DONE: f64 = 2.0;
const GAP: f32 = 8.0;
/// The mark's height, in capitals of the name beside it.
const MARK_RISE: f64 = 1.2;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Ratio {
    #[default]
    Tall,
    Square,
    Wide,
}

impl Ratio {
    pub(super) const NAMES: [(Self, &str); 3] = [
        (Self::Tall, "4:5"),
        (Self::Square, "1:1"),
        (Self::Wide, "16:9"),
    ];

    pub(super) fn name(self) -> &'static str {
        let name = Self::NAMES.iter().find(|(ratio, _)| *ratio == self);
        name.map_or("", |(_, name)| name)
    }

    fn size(self) -> [f64; 2] {
        match self {
            Self::Tall => [1600.0, 2000.0],
            Self::Square => [1800.0, 1800.0],
            Self::Wide => [2400.0, 1350.0],
        }
    }
}

/// What the card looks like. Until a theme is picked it has that of the window.
#[derive(Clone, Copy, Default)]
pub(super) struct Choice {
    ratio: Ratio,
    light: Option<bool>,
    hide_cost: bool,
}

/// What the card is made of.
pub(super) struct Source<'a> {
    pub story: Story<'a>,
    pub brands: &'a [[f64; 3]],
    /// Whether the window is light.
    pub light: bool,
    /// Whether the last chapter stands, so that nothing is held up.
    pub ready: bool,
    pub canvas: &'a Canvas,
}

/// The square with the picture, in pixels of the finished card.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Art {
    x: f64,
    y: f64,
    size: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    size: [f64; 2],
    pad: f64,
    art: Art,
    /// The figures along the foot.
    width: f64,
    columns: usize,
    wide: bool,
}

impl Plan {
    fn new(ratio: Ratio) -> Self {
        let size @ [w, h] = ratio.size();
        let pad = (w.min(h) * 0.07).round();
        let wide = ratio == Ratio::Wide;
        let art = if wide {
            Art {
                x: w - h - pad * 0.35,
                y: 0.0,
                size: h,
            }
        } else if ratio == Ratio::Square {
            Art {
                x: (w - h * 0.8) / 2.0,
                y: h * 0.03,
                size: h * 0.8,
            }
        } else {
            Art {
                x: (w - w * 1.02) / 2.0,
                y: h * 0.085,
                size: w * 1.02,
            }
        };
        Self {
            size,
            pad,
            art,
            width: if wide {
                w - h - pad * 1.2
            } else {
                w - pad * 2.0
            },
            columns: if wide { 2 } else { 4 },
            wide,
        }
    }

    fn body(&self) -> f64 {
        self.size[0].min(self.size[1]) * 0.0235
    }

    /// Where the line above the figures is.
    fn foot(&self, stats: usize) -> f64 {
        let body = self.body();
        let rows = stats.div_ceil(self.columns) as f64;
        self.size[1] - self.pad - rows * body * 5.0 + body * 0.8
    }
}

/// The picture as large as its own rays allow: a year that peaks at the turn may fill the card,
/// and one whose longest rays point down ends above the foot.
fn place_art(art: Art, particles: &Particles, top: f64, bottom: f64) -> Art {
    let (mut up, mut down) = (0.0_f64, 0.0_f64);
    for at in &particles.pos {
        up = up.max(f64::from(at[1]));
        down = down.max(-f64::from(at[1]));
    }
    // It shows 1.6 to either side of the middle.
    let size = art.size.min((bottom - top) / (up + down) * 3.2);
    let unit = size / 3.2;
    let middle = (art.y + art.size / 2.0)
        .min(bottom - down * unit)
        .max(top + up * unit);
    Art {
        x: art.x + (art.size - size) / 2.0,
        y: middle - size / 2.0,
        size,
    }
}

/// Columns as wide as what they hold, sharing what is left. In a crowded row the widest give way.
fn share_columns(natural: &[f64], total: f64) -> Vec<(f64, f64)> {
    let (mut left, mut most) = (total, f64::INFINITY);
    let mut sorted = natural.to_vec();
    sorted.sort_by(f64::total_cmp);
    for (index, &width) in sorted.iter().enumerate() {
        let even = left / (natural.len() - index) as f64;
        if width > even {
            most = most.min(even);
        }
        left -= width.min(most);
    }
    let spare = left.max(0.0) / natural.len() as f64;
    let mut x = 0.0;
    let columns = natural.iter().map(|&width| {
        let width = width.min(most) + spare;
        x += width;
        (x - width, width)
    });
    columns.collect()
}

/// Everything a thread needs to put the card together.
struct Sheet {
    ctx: Context,
    /// All of its text but the mark.
    face: FontFamily,
    mark: FontFamily,
    plan: Plan,
    light: bool,
    scale: f64,
    title: String,
    total: String,
    unit: &'static str,
    cost: String,
    stats: Vec<(&'static str, String)>,
}

/// Where a line of text begins, ends or has its middle.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Left,
    Middle,
}

/// The text of a card before it is drawn.
struct Pen<'a> {
    sheet: &'a Sheet,
    ctx: &'a Context,
    lines: Vec<(Arc<Galley>, [f64; 2], f64)>,
}

impl Pen<'_> {
    fn set(&self, words: &str, family: &FontFamily, size: f64, spacing: f64) -> Arc<Galley> {
        let size = (size * self.sheet.scale) as f32;
        let format = TextFormat {
            extra_letter_spacing: spacing as f32 * size,
            ..TextFormat::simple(FontId::new(size, family.clone()), Color32::WHITE)
        };
        let job = LayoutJob::single_section(words.to_owned(), format);
        self.ctx.fonts_mut(|fonts| fonts.layout_job(job))
    }

    fn width(&self, words: &str, family: &FontFamily, size: f64) -> f64 {
        f64::from(self.set(words, family, size, 0.0).size().x) / self.sheet.scale
    }

    /// Writes a line on the baseline at `at`.
    fn write(&mut self, galley: Arc<Galley>, at: [f64; 2], side: Side, strength: f64) {
        let scale = self.sheet.scale;
        let shift = if side == Side::Middle {
            f64::from(galley.size().x) / 2.0
        } else {
            0.0
        };
        self.lines
            .push((galley, [at[0] * scale - shift, at[1] * scale], strength));
    }

    /// Cuts text that is wider than `most`.
    fn fit(&self, words: &str, family: &FontFamily, size: f64, most: f64) -> String {
        if self.width(words, family, size) <= most {
            return words.to_owned();
        }
        let mut cut: Vec<char> = words.chars().collect();
        loop {
            let tried: String = cut.iter().collect();
            if cut.len() <= 1 || self.width(&format!("{tried}…"), family, size) <= most {
                return format!("{}…", tried.trim_end());
            }
            cut.pop();
        }
    }
}

/// The ink of the first letter: its left edge, its width, and how far it is over and under the
/// baseline.
pub(super) fn ink_of(galley: &Galley) -> [f64; 4] {
    let glyph = galley.rows.first().and_then(|row| row.glyphs.first());
    let Some(glyph) = glyph else {
        return [0.0; 4];
    };
    let ink = glyph.uv_rect;
    [
        ink.offset.x,
        ink.size.x,
        -ink.offset.y,
        ink.offset.y + ink.size.y,
    ]
    .map(f64::from)
}

impl Sheet {
    fn ink(&self) -> [f64; 3] {
        ink(self.light)
    }

    fn quiet(&self) -> f64 {
        if self.light { 0.66 } else { 0.62 }
    }

    /// Puts the card together. `art` is the picture with its place.
    fn compose(&self, art: Art, picture: &[u8]) -> RgbaImage {
        let ground: [u8; 3] = if self.light {
            [0xf7, 0xf7, 0xf5]
        } else {
            [0x0e, 0x10, 0x13]
        };
        let [width, height] = self
            .plan
            .size
            .map(|side| (side * self.scale).round() as u32);
        let [red, green, blue] = ground;
        let mut card = RgbaImage::from_pixel(width, height, image::Rgba([red, green, blue, 255]));
        let side = (art.size * self.scale).round() as usize;
        let [left, top] = [art.x, art.y].map(|at| (at * self.scale).round() as i64);
        for (index, pixel) in picture.as_chunks::<4>().0.iter().enumerate() {
            let x = left + (index % side) as i64;
            let y = top + (index / side) as i64;
            if let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y))
                && let Some(under) = card.get_pixel_mut_checked(x, y)
            {
                // The picture comes multiplied by how much it covers.
                let rest = 255 - u32::from(pixel[3]);
                for part in 0..3 {
                    let below = (u32::from(under[part]) * rest + 127) / 255;
                    under[part] = (u32::from(pixel[part]) + below).min(255) as u8;
                }
            }
        }
        let input = RawInput {
            max_texture_side: Some(8192),
            ..RawInput::default()
        };
        self.ctx.set_theme(if self.light {
            egui::Theme::Light
        } else {
            egui::Theme::Dark
        });
        let mut lines = Vec::new();
        let mut atlas = ColorImage::default();
        let mut output = self.ctx.run_ui(input, |ui| {
            let mut pen = Pen {
                sheet: self,
                ctx: ui.ctx(),
                lines: Vec::new(),
            };
            self.write(&mut pen, &mut card, art);
            lines = pen.lines;
            atlas = ui.ctx().fonts(|fonts| fonts.image());
        });
        output.textures_delta.clear();
        for (galley, [x, y], strength) in lines {
            for row in &galley.rows {
                let start = row.glyphs.first().map_or(0.0, |glyph| glyph.pos.y);
                for glyph in &row.glyphs {
                    let ink = glyph.uv_rect;
                    let left = x + f64::from(row.pos.x + glyph.pos.x + ink.offset.x);
                    let top = y + f64::from(glyph.pos.y - start + ink.offset.y);
                    let [left, top] = [left, top].map(|at| at.round() as i64);
                    for v in ink.min[1]..ink.max[1] {
                        for u in ink.min[0]..ink.max[0] {
                            let cover = atlas[(usize::from(u), usize::from(v))].a();
                            let at = [
                                left + i64::from(u - ink.min[0]),
                                top + i64::from(v - ink.min[1]),
                            ];
                            self.dye(&mut card, at, f64::from(cover) / 255.0 * strength);
                        }
                    }
                }
            }
        }
        card
    }

    /// Lays some ink on one pixel.
    fn dye(&self, card: &mut RgbaImage, [x, y]: [i64; 2], strength: f64) {
        if strength > 0.0
            && let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y))
            && let Some(pixel) = card.get_pixel_mut_checked(x, y)
        {
            for (part, ink) in self.ink().into_iter().enumerate() {
                let under = f64::from(pixel[part]);
                pixel[part] = (under + (ink * 255.0 - under) * strength).round() as u8;
            }
        }
    }

    fn write(&self, pen: &mut Pen, card: &mut RgbaImage, art: Art) {
        let Self { plan, face, .. } = self;
        let pad = plan.pad;
        // One figure holds the disc. Its cost, when shown, balances the unit across it.
        let (cx, cy) = (art.x + art.size / 2.0, art.y + art.size / 2.0);
        let reach = art.size * 0.34;
        let fit = |pen: &Pen, words: &str, family: &FontFamily, most: f64| {
            let size = most * art.size;
            size * (reach / pen.width(words, family, size)).min(1.0)
        };
        let size = fit(pen, &self.total, face, 0.115);
        // Digits stand about 0.72 of their size, so this is half of one.
        let half = size * 0.36;
        let priced = !self.cost.is_empty();
        let baseline = cy + half - if priced { 0.0 } else { art.size * 0.013 };
        let total = pen.set(&self.total, face, size, -0.035);
        pen.write(total, [cx, baseline], Side::Middle, 1.0);
        let size = fit(pen, self.unit, face, 0.026);
        let y = if priced {
            cy - half - art.size * 0.026
        } else {
            baseline + art.size * 0.046
        };
        let unit = pen.set(self.unit, face, size, 0.0);
        pen.write(unit, [cx, y], Side::Middle, self.quiet());
        if priced {
            let size = fit(pen, &self.cost, face, 0.034);
            let cost = pen.set(&self.cost, face, size, 0.0);
            pen.write(cost, [cx, baseline + art.size * 0.056], Side::Middle, 0.84);
        }

        // The year and the app, on one line.
        let head = plan.size[0].min(plan.size[1]) * 0.032;
        let title = pen.set(&self.title, face, head, 0.0);
        pen.write(title, [pad, pad + head * 0.8], Side::Left, 1.0);
        let below = if plan.wide { 2.1 } else { 0.8 };
        self.brand(pen, head * 0.8, pad + head * below);

        // The figures along the foot.
        let body = plan.body();
        let value = body * 1.75;
        let mut natural = vec![0.0_f64; plan.columns];
        if !plan.wide {
            for (index, (name, figure)) in self.stats.iter().enumerate() {
                let figure = pen.width(figure, face, value).min(plan.width * 0.36);
                let own = pen.width(name, face, body).max(figure) + body;
                let column = &mut natural[index % plan.columns];
                *column = column.max(own);
            }
        }
        let columns = share_columns(&natural, plan.width);
        let top = plan.foot(self.stats.len());
        for (index, (name, figure)) in self.stats.iter().enumerate() {
            let (x, width) = columns[index % plan.columns];
            let x = pad + x;
            let y = top + (index / plan.columns) as f64 * body * 5.0;
            if index % plan.columns == 0 {
                self.line(card, y);
            }
            let room = width - body;
            let name = pen.set(&pen.fit(name, face, body, room), face, body, 0.0);
            pen.write(name, [x, y + body * 1.9], Side::Left, self.quiet());
            let wide = pen.width(figure, face, value);
            let size = if wide > room {
                (value * 0.98 * (room / wide)).max(body * 0.95)
            } else {
                value
            };
            let figure = pen.set(&pen.fit(figure, face, size, room), face, size, 0.0);
            pen.write(figure, [x, y + body * 3.9], Side::Left, 1.0);
        }
    }

    /// A line of two pixels across the figures, as far as it covers each row.
    fn line(&self, card: &mut RgbaImage, y: f64) {
        let [top, bottom] = [y - 1.0, y + 1.0].map(|y| y * self.scale);
        let [left, right] = [self.plan.pad, self.plan.pad + self.plan.width]
            .map(|x| (x * self.scale).round() as i64);
        for row in top.floor() as i64..bottom.ceil() as i64 {
            let covered = bottom.min(row as f64 + 1.0) - top.max(row as f64);
            for x in left..right {
                self.dye(card, [x, row], 0.16 * covered);
            }
        }
    }

    /// The app's mark beside its name. As tall as the capitals it would read as one more letter,
    /// so it stands a little taller and reaches past them as far above as below.
    fn brand(&self, pen: &mut Pen, size: f64, y: f64) {
        let name = pen.set("Token Monitor", &self.face, size, 0.0);
        let [_, _, capital, _] = ink_of(&name);
        let drawn = ink_of(&pen.set("Σ", &self.mark, size, 0.0));
        let tall = capital * MARK_RISE;
        let mark = pen.set("Σ", &self.mark, size * tall / (drawn[2] + drawn[3]), 0.0);
        let [left, width, _, under] = ink_of(&mark).map(|part| part / self.scale);
        let gap = size * 0.4;
        let start = if self.plan.wide {
            self.plan.pad
        } else {
            let name = f64::from(name.size().x) / self.scale;
            self.plan.size[0] - self.plan.pad - name - gap - width
        };
        let raised = (tall - capital) / self.scale / 2.0 - under;
        pen.write(mark, [start - left, y + raised], Side::Left, self.quiet());
        pen.write(name, [start + width + gap, y], Side::Left, self.quiet());
    }
}

fn ink(light: bool) -> [f64; 3] {
    if light {
        [0.12, 0.12, 0.11]
    } else {
        [0.93, 0.95, 0.98]
    }
}

fn png(card: &RgbaImage) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    let (width, height) = card.dimensions();
    PngEncoder::new(&mut png)
        .write_image(card, width, height, ExtendedColorType::Rgba8)
        .ok()?;
    Some(png)
}

fn color_image(card: &RgbaImage) -> ColorImage {
    let size = [card.width(), card.height()].map(|side| side as usize);
    ColorImage::from_rgba_unmultiplied(size, card)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Send {
    Save,
    Copy,
}

/// What a card looks like, to know whether the preview still shows it.
#[derive(Clone, Copy, PartialEq)]
struct Key {
    ratio: Ratio,
    light: bool,
    hide_cost: bool,
    pixels: [u32; 2],
    version: u32,
}

enum Made {
    Preview(ColorImage),
    Copy(ColorImage),
    /// A finished file, or `None` when it couldn't be written.
    File(Option<Vec<u8>>),
}

enum Step {
    /// The next frame makes the picture in the middle.
    Art(Box<Sheet>, Art),
    /// A thread puts the card together.
    Card(Receiver<Made>),
}

struct Job {
    key: Key,
    send: Option<Send>,
    step: Step,
}

#[derive(Default)]
pub(super) struct Export {
    preview: Option<(Key, TextureHandle)>,
    shows: f32,
    /// How far the name of the button without words has come in.
    hint: f32,
    wish: Option<Send>,
    job: Option<Job>,
    done: Option<(Send, f64)>,
    failed: bool,
    /// A preview that can't be made isn't tried again.
    given_up: Option<Key>,
    /// Changes with the words of the card.
    pub version: u32,
}

impl Export {
    /// Forgets the picture and whatever was asked for.
    pub(super) fn rest(&mut self) {
        *self = Self {
            version: self.version,
            ..Self::default()
        };
    }

    /// Whether the next frame has something to do for the card.
    pub(super) fn waits(&self) -> bool {
        let art = |job: &Job| matches!(job.step, Step::Art(..));
        self.wish.is_some() || self.job.as_ref().is_some_and(art)
    }

    /// Takes the steps of a card that is being made, and starts the next one.
    pub(super) fn follow(&mut self, ui: &Ui, choice: Choice, source: &Source) {
        if let Some(job) = self.job.take() {
            self.job = self.step(ui, job, source);
        }
        let light = choice.light.unwrap_or(source.light);
        let [w, h] = choice.ratio.size();
        let shown = vec2(PREVIEW, PREVIEW * (h / w) as f32) * ui.pixels_per_point();
        let key = Key {
            ratio: choice.ratio,
            light,
            hide_cost: choice.hide_cost,
            pixels: [shown.x, shown.y].map(|side| side.round() as u32),
            version: self.version,
        };
        let sending = self.job.as_ref().is_some_and(|job| job.send.is_some());
        let current = self
            .preview
            .as_ref()
            .is_some_and(|(shown, _)| *shown == key)
            || self.job.as_ref().is_some_and(|job| job.key == key)
            || self.given_up == Some(key);
        let send = self.wish.take_if(|_| !sending);
        if send.is_some() || !sending && !current && source.ready {
            let scale = if send.is_some() { 1.0 } else { PREVIEW_SCALE };
            let (sheet, art) = ask(ui, choice.ratio, light, choice.hide_cost, scale, source);
            let step = Step::Art(Box::new(sheet), art);
            self.job = Some(Job { key, send, step });
        }
    }

    fn give_up(&mut self, key: Key, send: Option<Send>) {
        if send.is_some() {
            self.failed = true;
        } else {
            self.given_up = Some(key);
        }
    }

    fn step(&mut self, ui: &Ui, mut job: Job, source: &Source) -> Option<Job> {
        match job.step {
            Step::Art(sheet, art) => {
                let Some(picture) = source.canvas.take() else {
                    job.step = Step::Art(sheet, art);
                    return Some(job);
                };
                let Ok(picture) = picture else {
                    self.give_up(job.key, job.send);
                    return None;
                };
                let (sender, receiver) = channel();
                let (ctx, window) = (ui.ctx().clone(), ui.ctx().viewport_id());
                let (send, pixels) = (job.send, job.key.pixels);
                std::thread::spawn(move || {
                    let card = sheet.compose(art, &picture);
                    let made = match send {
                        Some(Send::Save) => Made::File(png(&card)),
                        Some(Send::Copy) => Made::Copy(color_image(&card)),
                        None => {
                            let small = resize(&card, pixels[0], pixels[1], FilterType::CatmullRom);
                            Made::Preview(color_image(&small))
                        }
                    };
                    // Nobody waits for it any more when the page was left.
                    if sender.send(made).is_ok() {
                        ctx.request_repaint_of(window);
                    }
                });
                job.step = Step::Card(receiver);
                Some(job)
            }
            Step::Card(ref receiver) => match receiver.try_recv() {
                Err(TryRecvError::Empty) => Some(job),
                Err(TryRecvError::Disconnected) => {
                    self.give_up(job.key, job.send);
                    None
                }
                Ok(made) => {
                    self.finish(ui, job.key, made, source);
                    None
                }
            },
        }
    }

    fn finish(&mut self, ui: &Ui, key: Key, made: Made, source: &Source) {
        let sent = match made {
            Made::Preview(image) => {
                let options = TextureOptions::LINEAR;
                let texture = ui.ctx().load_texture("recap-card", image, options);
                self.preview = Some((key, texture));
                return;
            }
            Made::Copy(image) => {
                ui.ctx().copy_image(image);
                Some(Send::Copy)
            }
            Made::File(None) => None,
            Made::File(Some(png)) => {
                let range = match source.story.snap.range {
                    Range::Year(year) => year.to_string(),
                    Range::Rolling => "rolling365".to_owned(),
                };
                let ratio = key.ratio.name().replace(':', "x");
                let name = format!("token-monitor-{range}-{ratio}.png");
                let title = phrase(ui, "Save image");
                let Some(path) = file_picker::save(title, &name, ["PNG", "*.png", "png"]) else {
                    return;
                };
                keep(&path, &png)
            }
        };
        self.failed = sent.is_none();
        let until = ui.input(|input| input.time) + DONE;
        self.done = sent.map(|send| (send, until));
    }
}

/// Saves the card. A file it replaces stays whole until all of the new one is there.
fn keep(path: &Path, png: &[u8]) -> Option<Send> {
    atomic_file::write(path, png).ok().map(|()| Send::Save)
}

/// Asks for the picture in the middle, and gathers the words around it.
fn ask(
    ui: &Ui,
    ratio: Ratio,
    light: bool,
    hide_cost: bool,
    scale: f64,
    source: &Source,
) -> (Sheet, Art) {
    let story = &source.story;
    let ink = ink(light);
    let palette = Palette {
        ink,
        accent: if light {
            [0.12, 0.46, 0.78]
        } else {
            [0.45, 0.74, 0.96]
        },
        tools: source
            .brands
            .iter()
            .map(|&brand| legible(brand, light, ink))
            .collect(),
    };
    let env = Env {
        snap: story.snap,
        palette: &palette,
        glyph: &[],
        size: [1.0; 2],
        gutter: 0.0,
        revealed: true,
        still: true,
    };
    let (mut shape, particles) = form(Beat::Finale, story.field, &env);
    let plan = Plan::new(ratio);
    let stats = story.stats();
    let art = if plan.wide {
        plan.art
    } else {
        let bottom = plan.foot(stats.len()) - plan.body();
        place_art(plan.art, &particles, plan.size[1] * 0.04, bottom)
    };
    let side = (art.size * scale).round() as i32;
    source.canvas.ask(Still {
        seed: story.field.seed.clone(),
        frame: stage::still(&shape, side, light, ink),
        order: stage::aim(&mut shape, particles, From::Place),
    });
    let ctx = Context::default();
    ctx.set_fonts(ui.ctx().fonts(|fonts| fonts.definitions().clone()));
    let spent = story.snap.cost.as_ref().filter(|_| !hide_cost);
    let sheet = Sheet {
        ctx,
        face: bold_font(ui, 1.0).family,
        mark: mark_font(ui),
        plan,
        light,
        scale,
        title: story.card_title(),
        total: story.total(),
        unit: phrase(ui, "Tokens"),
        cost: spent.map_or_else(String::new, |cost| story.money(cost.total)),
        stats,
    };
    (sheet, art)
}

/// Where the controls are, from the top left corner of their part.
struct Places {
    preview: Option<Rect>,
    /// The formats, the themes and the switch.
    picks: Vec<Rect>,
    /// Those that save the picture and the video, and the one that copies the picture.
    buttons: [Rect; 3],
    status: Rect,
    height: f32,
}

const COPY_SIZE: f32 = 32.0;
/// The sign that something is done, with the gap to the word after it.
const CHECK: f32 = 18.0;

/// Says in the place of a button that it is done, for some seconds more.
fn say_done(ui: &Ui, place: Rect, words: &str, ink: Color32, seconds: f64) {
    let words = cut(ui, words, font(ui, 12.0), ink, f32::INFINITY);
    let wide = if words.is_empty() {
        13.0
    } else {
        words.size().x + CHECK
    };
    let left = place.center().x - wide / 2.0;
    let middle = place.center().y;
    let check = Rect::from_center_size(pos2(left + 6.5, middle), Vec2::splat(13.0));
    paint(ui.painter(), icons::CHECK, check, ink);
    let at = pos2(left + CHECK, middle - words.size().y / 2.0);
    ui.painter().galley(at, words, ink);
    let left = std::time::Duration::from_secs_f64(seconds.max(0.0));
    ui.ctx().request_repaint_after(left);
}

impl Choice {
    fn themes(ui: &Ui) -> [(bool, &'static str); 2] {
        [(false, phrase(ui, "Dark")), (true, phrase(ui, "Light"))]
    }

    fn places(self, ui: &Ui, film: &Film, video: &video::Export, room: Room, width: f32) -> Places {
        let [w, h] = self.ratio.size();
        let beside = !room.narrow || room.upright;
        let preview = (!room.lowest).then(|| {
            let height = match self.ratio {
                Ratio::Tall => 148.0,
                _ => (PREVIEW * (h / w) as f32).round(),
            };
            vec2(PREVIEW, height)
        });
        let left = if beside && preview.is_some() {
            PREVIEW + 16.0
        } else {
            0.0
        };
        let strip = HEIGHT;
        let mut sizes = vec![
            rows::segments_width(ui, 11.0, Ratio::NAMES.map(|(_, name)| name)),
            rows::segments_width(ui, 11.0, Self::themes(ui).map(|(_, name)| name)),
        ];
        if film.snap.cost.is_some() {
            sizes.push(button_size(ui, phrase(ui, "Show cost")).x - 32.0 + GAP + 34.0);
        }
        let mut at = pos2(left, 0.0);
        let mut place = |size: Vec2| {
            if at.x > left && at.x + size.x > width {
                at = pos2(left, at.y + size.y + GAP);
            }
            let rect = Rect::from_min_size(at, size);
            at.x += size.x + GAP;
            rect
        };
        let mut picks: Vec<_> = sizes
            .into_iter()
            .map(|size| place(vec2(size, strip)))
            .collect();
        let start = picks.last().map_or(0.0, |rect| rect.bottom()) + 12.0;
        at = pos2(left, start);
        let mut place = |size: Vec2| {
            if at.x > left && at.x + size.x > width {
                at = pos2(left, at.y + size.y + GAP);
            }
            let rect = Rect::from_min_size(at, size);
            at.x += size.x + GAP;
            rect
        };
        // As wide as the longer of its words, so that nothing moves when it is done.
        let saved = button_size(ui, phrase(ui, "Saved")).x + CHECK;
        let mut wide = |name: &str| {
            let size = button_size(ui, name);
            place(vec2(size.x.max(saved), size.y))
        };
        let mut buttons = [
            wide(phrase(ui, "Save image")),
            wide(&video::button_name(ui, video)),
            Rect::ZERO,
        ];
        buttons[2] = place(Vec2::splat(COPY_SIZE));
        let mut bottom = buttons[2].bottom();
        let mut status = Rect::from_min_size(pos2(left, bottom + 6.0), vec2(width - left, 0.0));
        if film.export.failed || video.failed() {
            status.max.y += 18.0;
            bottom = status.max.y;
        }
        let mut height = bottom;
        let preview = preview.map(|size| {
            if !beside {
                height = bottom + 10.0 + size.y;
                return Rect::from_min_size(pos2(0.0, bottom + 10.0), size);
            }
            height = height.max(148.0);
            // Both stand on the same line.
            let down = vec2(0.0, height - bottom);
            for rect in picks.iter_mut().chain(&mut buttons).chain([&mut status]) {
                *rect = rect.translate(down);
            }
            Rect::from_min_size(pos2(0.0, height - size.y), size)
        });
        Places {
            preview,
            picks,
            buttons,
            status,
            height,
        }
    }

    pub(super) fn height(
        self,
        ui: &Ui,
        film: &Film,
        video: &video::Export,
        room: Room,
        width: f32,
    ) -> f32 {
        self.places(ui, film, video, room, width).height
    }
}

fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    film: &mut Film,
    rect: Rect,
    value: &mut T,
    options: &[(T, &str)],
) {
    let buttons = options.iter().map(|&(option, name)| {
        let width = rows::segment_width(ui, LABEL, name);
        (name.to_owned(), option == *value, width)
    });
    let buttons: Vec<_> = buttons.collect();
    if let Some(index) = strip(ui, film, options[0].1, rect, &buttons) {
        *value = options[index].0;
    }
}

/// Draws the preview, what can be chosen and the buttons.
pub(super) fn controls(page: &mut Page, ui: &mut Ui, film: &mut Film, room: Room, rect: Rect) {
    // Clicks between the controls don't start anything else.
    ui.interact(rect, ui.scope_id().with("card"), Sense::click());
    let theme = film.theme;
    let look = Look::of(ui);
    let places = page.card.places(ui, film, &page.video, room, rect.width());
    let at = |place: Rect| place.translate(rect.min.to_vec2());
    if let Some(place) = places.preview {
        let place = at(place);
        let ready = film.export.preview.as_ref();
        let ready = ready.map(|(key, texture)| (key.ratio == page.card.ratio, texture.id()));
        let on = matches!(ready, Some((true, _)));
        let shows = film.fades.step(&mut film.export.shows, on, 0.4);
        if let Some((true, texture)) = ready {
            let ink = Color32::WHITE.gamma_multiply(shows);
            egui::Image::new((texture, place.size()))
                .corner_radius(6)
                .tint(ink)
                .paint_at(ui, place);
            let line = Stroke::new(1.0, look.line(0.14).gamma_multiply(shows));
            ui.painter()
                .rect_stroke(place, 6, line, StrokeKind::Outside);
        }
    }
    pick(
        ui,
        film,
        at(places.picks[0]),
        &mut page.card.ratio,
        &Ratio::NAMES,
    );
    let themes = Choice::themes(ui);
    let mut light = page.card.light.unwrap_or(theme.light);
    let was = light;
    pick(ui, film, at(places.picks[1]), &mut light, &themes);
    if light != was {
        page.card.light = Some(light);
    }
    if let Some(place) = places.picks.get(2) {
        let place = at(*place);
        let name = phrase(ui, "Show cost");
        let words = cut(ui, name, font(ui, 12.0), theme.text, f32::INFINITY);
        let top = place.center().y - words.size().y / 2.0;
        ui.painter()
            .galley(pos2(place.left(), top), words, theme.text);
        let place = Rect::from_center_size(
            pos2(place.right() - 17.0, place.center().y),
            vec2(34.0, 20.0),
        );
        let mut shown = !page.card.hide_cost;
        ui.scope_builder(UiBuilder::new().max_rect(place), |ui| {
            let switch = rows::switch_response(ui, "Show cost", &mut shown);
            keep_arrows(ui, &switch, film);
        });
        page.card.hide_cost = !shown;
    }
    let now = ui.input(|input| input.time);
    film.export.done = film.export.done.filter(|(_, until)| *until > now);
    let [save, record, copy] = places.buttons.map(at);
    let mut wish = None;

    let done = film.export.done.filter(|(done, _)| *done == Send::Save);
    let name = phrase(ui, "Save image");
    let words = if done.is_some() { "" } else { name };
    let id = ui.scope_id().with("save");
    let pressed = button(ui, save, id, words, Dress::Primary);
    keep_arrows(ui, &pressed, film);
    if let Some((_, until)) = done {
        let name = phrase(ui, "Saved");
        pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        say_done(ui, save, name, theme.panel, until - now);
    }
    if pressed.clicked() {
        wish = Some(Send::Save);
    }

    let busy = page.video.percent().is_some();
    let done = page.video.done().filter(|_| !busy);
    let name = video::button_name(ui, &page.video);
    let words = if done.is_some() { "" } else { &name };
    let dress = if busy { Dress::Busy } else { Dress::Plain };
    let id = ui.scope_id().with("video");
    let pressed = button(ui, record, id, words, dress);
    keep_arrows(ui, &pressed, film);
    if let Some(until) = done {
        let name = phrase(ui, "Saved");
        pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        say_done(ui, record, name, theme.text, until - now);
    } else if busy {
        let name = phrase(ui, "Cancel");
        pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    }
    if pressed.clicked() && busy {
        page.video.cancel();
    } else if pressed.clicked() {
        let wish = video::Wish {
            frame: film.frame.clone(),
            range: film.snap.range,
            hide_names: page.hide_names,
            hide_cost: page.card.hide_cost,
            light: page.card.light.unwrap_or(theme.light),
            ratio: page.card.ratio,
        };
        page.video.start(ui, wish);
    }

    let done = film.export.done.filter(|(done, _)| *done == Send::Copy);
    let id = ui.scope_id().with("copy");
    let pressed = button(ui, copy, id, "", Dress::Plain);
    keep_arrows(ui, &pressed, film);
    let name = if done.is_some() {
        text(ui, Text::RecapCopied)
    } else {
        phrase(ui, "Copy image")
    };
    pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    if let Some((_, until)) = done {
        say_done(ui, copy, "", theme.text, until - now);
    } else {
        let middle = Rect::from_center_size(copy.center(), Vec2::splat(15.0));
        paint(ui.painter(), icons::RECAP_COPY, middle, theme.text);
    }
    let over = pressed.hovered() || pressed.has_focus();
    let shows = film.fades.step(&mut film.export.hint, over, 0.16);
    let ink = theme.text.gamma_multiply(shows);
    let hint = phrase(ui, "Copy image");
    let hint = cut(ui, hint, bold_font(ui, 10.5), ink, f32::INFINITY);
    let hint_at = pos2(
        copy.center().x - hint.size().x / 2.0,
        copy.top() - 7.0 - hint.size().y,
    );
    ui.painter().galley(hint_at, hint, ink);
    if pressed.clicked() {
        wish = Some(Send::Copy);
    }
    if wish.is_some() {
        film.export.failed = false;
        film.export.done = None;
        film.export.wish = wish;
    }
    if film.export.failed || page.video.failed() {
        let place = at(places.status);
        let words = phrase(
            ui,
            if page.video.failed() {
                video::FAILURE
            } else {
                "Could not export the PNG"
            },
        );
        let galley = cut(ui, words, font(ui, 12.0), theme.quiet, place.width());
        ui.painter().galley(place.min, galley, theme.quiet);
        let status = ui.interact(place, ui.scope_id().with("status"), Sense::hover());
        status.widget_info(|| WidgetInfo::labeled(Role::Label, true, words));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::install_sans;

    #[test]
    fn every_format_keeps_the_places_of_the_original() {
        let plans = Ratio::NAMES.map(|(ratio, _)| {
            let plan = Plan::new(ratio);
            let art = [plan.art.x, plan.art.y, plan.art.size];
            (plan.pad, art, plan.width, plan.columns)
        });
        assert_eq!(
            plans,
            [
                (112.0, [-16.0, 170.0, 1632.0], 1376.0, 4),
                (126.0, [180.0, 54.0, 1440.0], 1548.0, 4),
                (95.0, [1016.75, 0.0, 1350.0], 936.0, 2),
            ]
        );
    }

    #[test]
    fn long_rays_stay_off_the_figures() {
        let art = Plan::new(Ratio::Tall).art;
        for (up, down) in [(1.2, 1.5), (0.9, 0.7), (0.4, 2.0), (1.6, 1.6)] {
            let pos = vec![[0.0, up, 0.0, 0.0], [0.0, -down, 0.0, 0.0]];
            let particles = Particles {
                pos,
                ..Particles::default()
            };
            let placed = place_art(art, &particles, 80.0, 1500.0);
            let (unit, middle) = (placed.size / 3.2, placed.y + placed.size / 2.0);
            assert!(middle - f64::from(up) * unit > 79.9);
            assert!(middle + f64::from(down) * unit < 1500.1);
            assert!(placed.size <= art.size);
        }
    }

    #[test]
    fn columns_are_as_wide_as_their_words_and_the_widest_give_way() {
        assert_eq!(
            share_columns(&[300.0, 500.0, 200.0, 700.0], 1376.0),
            [(0.0, 300.0), (300.0, 438.0), (738.0, 200.0), (938.0, 438.0)]
        );
        assert_eq!(
            share_columns(&[300.0, 100.0, 200.0, 150.0], 1376.0),
            [
                (0.0, 456.5),
                (456.5, 256.5),
                (713.0, 356.5),
                (1069.5, 306.5)
            ]
        );
        assert_eq!(
            share_columns(&[0.0; 2], 900.0),
            [(0.0, 450.0), (450.0, 450.0)]
        );
    }

    /// The part of a card that its ink covers, as left, top, right and bottom.
    fn inked(card: &RgbaImage, area: [u32; 4]) -> Option<[u32; 4]> {
        let ground = *card.get_pixel(card.width() - 1, card.height() - 1);
        let [left, top, right, bottom] = area;
        let spots = (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y)));
        let inked = spots.filter(|&(x, y)| *card.get_pixel(x, y) != ground);
        inked.fold(None, |found, (x, y)| {
            let [l, t, r, b] = found.unwrap_or([x, y, x, y]);
            Some([l.min(x), t.min(y), r.max(x), b.max(y)])
        })
    }

    #[test]
    fn a_card_holds_its_words_inside_its_edges() {
        for (ratio, _) in Ratio::NAMES {
            for (light, cost) in [(false, "$1,234"), (true, "")] {
                let plan = Plan::new(ratio);
                let source = Context::default();
                install_sans(&source);
                let mut faces = None;
                let mut output = source.run_ui(RawInput::default(), |ui| {
                    faces = Some((bold_font(ui, 1.0).family, mark_font(ui)));
                });
                output.textures_delta.clear();
                let (face, mark) = faces.unwrap();
                let ctx = Context::default();
                ctx.set_fonts(source.fonts(|fonts| fonts.definitions().clone()));
                let long = "a-model-with-quite-a-long-name-of-its-own".to_owned();
                let mut stats = vec![("Active days", "230".to_owned()); 7];
                stats.insert(3, ("Top model", long));
                let sheet = Sheet {
                    ctx,
                    face,
                    mark,
                    plan,
                    light,
                    scale: 0.5,
                    title: "My 2026".into(),
                    total: "634.9M".into(),
                    unit: "Tokens",
                    cost: cost.into(),
                    stats,
                };
                let side = (plan.art.size * 0.5).round() as usize;
                let card = sheet.compose(plan.art, &vec![0; side * side * 4]);
                let [w, h] = plan.size.map(|side| (side * 0.5) as u32);
                assert_eq!(card.dimensions(), (w, h));
                let [left, top, right, bottom] = inked(&card, [0, 0, w, h]).unwrap();
                let pad = (plan.pad * 0.5) as u32;
                assert!((pad - 2..pad + 6).contains(&left), "{left}");
                assert!(top > pad / 2 && bottom < h - pad / 2, "{top} {bottom}");
                assert!(right < w - pad + 3, "{right}");
                // The name of the app ends where the figures do, or starts with them.
                let head = inked(&card, [0, 0, w, pad + pad / 2]).unwrap();
                assert!(ratio == Ratio::Wide || (w - pad - head[2]) < 6, "{head:?}");
                // The total holds the disc's middle.
                let [x, y] = [plan.art.x, plan.art.y].map(|at| at + plan.art.size / 2.0);
                let reach = plan.art.size * 0.17;
                let disc = [x - reach, y - reach * 0.3, x + reach, y + reach * 0.2];
                let disc = inked(&card, disc.map(|side| (side * 0.5) as u32)).unwrap();
                let middle = f64::from(disc[0] + disc[2]);
                assert!((middle - x).abs() < 12.0, "{middle} {x}");
            }
        }
    }

    #[test]
    fn the_file_is_a_png_of_the_same_picture() {
        let card = RgbaImage::from_fn(20, 10, |x, y| image::Rgba([x as u8, y as u8, 9, 255]));
        let file = png(&card).unwrap();
        assert_eq!(image::load_from_memory(&file).unwrap().to_rgba8(), card);
    }

    #[test]
    fn a_card_replaces_an_older_one_as_a_whole() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("card.png");
        std::fs::write(&path, "older").unwrap();
        let older = std::fs::File::open(&path).unwrap();
        assert!(keep(&path, b"new").is_some());
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::io::read_to_string(older).unwrap(), "older");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        assert!(keep(&folder.path().join("gone/card.png"), b"new").is_none());
    }
}
