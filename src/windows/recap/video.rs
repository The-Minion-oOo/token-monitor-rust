//! The story as a video. A thread draws it again, frame by frame and out of sight, and hands
//! the frames to the encoder of the system. The page only shows how far that is.

use super::card::{Ratio, ink_of};
use super::data::Frame;
use super::engine::Target;
use super::page::{Page, Theme};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{Look, bold_font, fonts, mark_font};
use crate::recap::{Chapter, Range};
use crate::windows::{atomic_file, file_picker};
use eframe::egui::{
    Color32, Context, FontId, Pos2, RawInput, Rect, Shape, Ui, ViewportId, pos2, vec2,
};
use eframe::egui_glow::Painter;
use eframe::glow::{self, HasContext, PixelPackData};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel, sync_channel};
use std::time::Duration;

#[cfg(target_os = "macos")]
#[path = "video/av_foundation.rs"]
mod encoder;
#[cfg(target_os = "linux")]
#[path = "video/gstreamer.rs"]
mod encoder;
#[cfg(windows)]
#[path = "video/media_foundation.rs"]
mod encoder;
mod offscreen;

const FPS: u32 = 30;
const BITS_PER_SECOND: u32 = 10_000_000;
/// No story takes this long.
const MOST_FRAMES: u32 = 180 * FPS;
pub(super) const FAILURE: &str = "Could not export the video";
/// How long the button says that it is done, and how long an error stays, in seconds.
const DONE: f64 = 2.0;
const FAILED: f64 = 5.0;

/// The words stand further in than in a window, and there is no bar under them.
pub(super) const SIDE: f32 = 44.0;
pub(super) const CAPTION: f32 = 48.0;
pub(super) const TOP: f32 = 24.0;
pub(super) const STAGE_EDGE: [f64; 2] = [16.0; 2];
/// The seconds a question stays open.
pub(super) const ASK: f64 = 2.4;

/// The seconds a chapter holds after its last picture begins. A video goes faster.
pub(super) fn hold(chapter: Chapter) -> f64 {
    match chapter {
        Chapter::Open => 3.6,
        Chapter::Year | Chapter::Agent | Chapter::Clock => 4.0,
        Chapter::Projects | Chapter::Value => 4.0,
        Chapter::Tools => 4.2,
        Chapter::Models => 4.6,
        Chapter::Peak => 4.4,
        Chapter::Output | Chapter::Finale => 3.8,
    }
}

/// What makes a page a video.
pub(super) struct Reel {
    pub theme: Theme,
    pub hide_cost: bool,
    /// How much of the story was told, up to 1.
    pub told: f64,
    pub over: bool,
}

/// The colours are those of the card, whatever the window has.
fn theme(light: bool) -> Theme {
    let text = if light {
        Color32::from_rgb(31, 31, 28)
    } else {
        Color32::from_rgb(237, 242, 250)
    };
    Theme {
        light,
        text,
        quiet: text.gamma_multiply(if light { 0.66 } else { 0.62 }),
        accent: if light {
            Color32::from_rgb(22, 98, 169)
        } else {
            Color32::from_rgb(115, 189, 245)
        },
        panel: if light {
            Color32::from_rgb(247, 247, 245)
        } else {
            Color32::from_rgb(14, 16, 19)
        },
    }
}

/// The size of a video in pixels, and how many of them make a point.
fn size(ratio: Ratio) -> ([u32; 2], f32) {
    match ratio {
        Ratio::Tall => ([1080, 1350], 1.5),
        Ratio::Square => ([1080, 1080], 1.35),
        Ratio::Wide => ([1920, 1080], 1.5),
    }
}

/// A page that plays the story by itself.
fn reel(wish: &Wish) -> Page {
    let mut page = Page::default();
    page.play_from_start();
    page.range = Some(wish.range);
    page.hide_names = wish.hide_names;
    page.reel = Some(Reel {
        theme: theme(wish.light),
        hide_cost: wish.hide_cost,
        told: 0.0,
        over: false,
    });
    page
}

/// What to record.
pub(super) struct Wish {
    pub frame: Frame,
    pub range: Range,
    pub hide_names: bool,
    pub hide_cost: bool,
    pub light: bool,
    pub ratio: Ratio,
}

/// The kind of file an encoder makes.
#[derive(Clone, Copy)]
struct Kind {
    name: &'static str,
    extension: &'static str,
}

/// A video in a file that goes with this.
struct Recording {
    path: PathBuf,
    kind: Kind,
}

impl Recording {
    /// A place for a new one, in a folder that others can't read.
    fn new(kind: Kind) -> std::io::Result<Self> {
        let folder = std::env::temp_dir().join("token-monitor-recap-video");
        // What an app that was ended has left behind.
        let old = |path: &Path| {
            let changed = fs::metadata(path).and_then(|about| about.modified());
            changed.is_ok_and(|at| {
                at.elapsed()
                    .is_ok_and(|age| age > Duration::from_secs(3600))
            })
        };
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if old(&entry.path()) {
                let _ = fs::remove_file(entry.path());
            }
        }
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&folder)?;
        let name = format!("{}.{}", uuid::Uuid::new_v4(), kind.extension);
        let path = folder.join(name);
        Ok(Self { path, kind })
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

struct Job {
    /// In thousandths.
    told: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    recording: Receiver<Result<Recording, String>>,
    /// What the file is called, before its kind.
    name: String,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The video that is being made, and what became of the last one.
#[derive(Default)]
pub(super) struct Export {
    job: Option<Job>,
    done: Option<f64>,
    failed: Option<f64>,
}

impl Export {
    /// How much is there, in percent.
    pub(super) fn percent(&self) -> Option<u32> {
        let told = self.job.as_ref()?.told.load(Ordering::Relaxed);
        Some((told + 5) / 10)
    }

    /// The seconds the button still says that it is done.
    pub(super) fn done(&self) -> Option<f64> {
        self.done
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.is_some()
    }

    pub(super) fn cancel(&mut self) {
        self.job = None;
    }

    pub(super) fn start(&mut self, ui: &Ui, wish: Wish) {
        if self.job.is_some() {
            return;
        }
        let range = match wish.range {
            Range::Year(year) => year.to_string(),
            Range::Rolling => "rolling365".to_owned(),
        };
        let ratio = wish.ratio.name().replace(':', "x");
        let name = format!("token-monitor-{range}-{ratio}");
        let told = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, recording) = channel();
        let (ctx, window) = (fonts::copy(ui.ctx()), ui.ctx().viewport_id());
        let screen = ui.ctx().clone();
        let (telling, stopping) = (Arc::clone(&told), Arc::clone(&stop));
        std::thread::spawn(move || {
            let tell = |share: f64| {
                let share = (share * 1000.0) as u32;
                let was = telling.swap(share, Ordering::Relaxed);
                if (share + 5) / 10 != (was + 5) / 10 {
                    screen.request_repaint_of(window);
                }
                !stopping.load(Ordering::Relaxed)
            };
            let made = record(&ctx, wish, tell);
            if sender.send(made).is_ok() {
                screen.request_repaint_of(window);
            }
        });
        *self = Self {
            job: Some(Job {
                told,
                stop,
                recording,
                name,
            }),
            ..Self::default()
        };
    }

    /// Asks where to save a video that is finished. The page it was started on may be gone.
    fn follow(&mut self, ui: &Ui) {
        let now = ui.input(|input| input.time);
        for until in [&mut self.done, &mut self.failed] {
            until.take_if(|until| *until <= now);
            if let Some(until) = until {
                let left = Duration::from_secs_f64(*until - now);
                ui.ctx().request_repaint_after(left);
            }
        }
        let Some(job) = &self.job else {
            return;
        };
        let made = match job.recording.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("The recording ended early".to_owned()),
            Ok(made) => made,
        };
        let saved = made.and_then(|recording| {
            let title = phrase(ui, "Save video");
            let Kind { name, extension } = recording.kind;
            let pattern = format!("*.{extension}");
            let file = format!("{}.{extension}", job.name);
            let Some(path) = file_picker::save(title, &file, [name, &pattern, extension]) else {
                return Ok(false);
            };
            let video = fs::read(&recording.path).map_err(|error| error.to_string())?;
            atomic_file::write(&path, &video).map_err(|error| error.to_string())?;
            Ok(true)
        });
        self.job = None;
        // The dialog may have been open for long.
        ui.ctx().request_repaint();
        match saved {
            Ok(true) => self.done = Some(now + DONE),
            Ok(false) => (),
            Err(error) => {
                eprintln!("Could not export the recap video: {error}");
                self.failed = Some(now + FAILED);
            }
        }
    }
}

impl Page {
    /// Goes on with a video on every page of the Dashboard.
    pub(in crate::windows) fn follow_video(&mut self, ui: &Ui) {
        self.video.follow(ui);
    }

    /// Nobody waits for a video any more.
    pub(in crate::windows) fn stop_video(&mut self) {
        self.video = Export::default();
    }
}

/// What the button that makes a video says.
pub(super) fn button_name(ui: &Ui, export: &Export) -> String {
    export.percent().map_or_else(
        || phrase(ui, "Save video").to_owned(),
        |percent| fill(ui, "{pct}% · Cancel", &[("pct", &percent)]),
    )
}

/// The name of the app in the corner.
pub(super) fn draw_brand(ui: &Ui, ink: Color32, area: Rect) {
    let painter = ui.painter();
    let set = |words: &str, font: FontId| painter.layout_no_wrap(words.to_owned(), font, ink);
    let name = set("Token Monitor", bold_font(ui, 13.0));
    let size = bold_font(ui, 15.0).size;
    let mark = set("Σ", FontId::new(size, mark_font(ui)));
    let top = area.top() + 28.0;
    // Both stand on one line.
    let [above, below] = [&mark, &name].map(|words| {
        let row = words.rows.first();
        row.and_then(|row| row.glyphs.first())
            .map_or(0.0, |glyph| glyph.pos.y)
    });
    let [_, _, _, under] = ink_of(&mark);
    let left = area.right() - name.size().x - 6.0 - mark.size().x;
    let line = top + above.max(below);
    let under = under as f32 / ui.pixels_per_point();
    painter.galley(pos2(left, line - above - under), mark, ink);
    painter.galley(pos2(area.right() - name.size().x, line - below), name, ink);
}

/// Draws the story from its beginning to its end. `tell` hears how much was told, and answers
/// whether to go on.
fn record(ctx: &Context, wish: Wish, tell: impl Fn(f64) -> bool) -> Result<Recording, String> {
    let recording = Recording::new(encoder::kind()?).map_err(|error| error.to_string())?;
    let (pixels, scale) = size(wish.ratio);
    let [width, height] = pixels;
    let screen = offscreen::Screen::new()?;
    let gl = &screen.gl;
    let mut painter =
        Painter::new(Arc::clone(gl), "", None, true).map_err(|error| error.to_string())?;
    let target = Target::new(
        gl,
        pixels.map(|side| side as i32),
        glow::RGBA8,
        glow::UNSIGNED_BYTE,
    )?;
    let theme = theme(wish.light);
    Look {
        accent: theme.accent,
        text: theme.text,
        muted: theme.quiet,
        panel: theme.panel,
        sunken: theme.panel,
        surface: theme.panel,
        overlay: theme.text,
        line: theme.text,
        success: theme.accent,
    }
    .save(ctx, ctx.theme());
    let mut page = reel(&wish);
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32) / scale);
    let limit = painter.max_texture_side();
    let path = recording.path.clone();
    let drawn = std::thread::scope(|scope| {
        // Two frames wait for the encoder at most, and their room is used again.
        let (frames, pictures) = sync_channel::<Vec<u8>>(2);
        let (used, spare) = channel();
        let encoding = scope.spawn(move || {
            let mut encoder = encoder::Encoder::new(&path, pixels)?;
            let mut planes = Vec::new();
            for picture in pictures {
                to_planes(&picture, pixels, &mut planes);
                let _ = used.send(picture);
                encoder.add(&planes)?;
            }
            encoder.finish()
        });
        let mut whole = false;
        for index in 0..MOST_FRAMES {
            let mut input = RawInput {
                screen_rect: Some(rect),
                time: Some(f64::from(index) / f64::from(FPS)),
                max_texture_side: Some(limit),
                ..RawInput::default()
            };
            let window = input.viewports.entry(ViewportId::ROOT).or_default();
            window.native_pixels_per_point = Some(scale);
            let mut output = ctx.run_ui(input, |ui| {
                ui.painter().rect_filled(rect, 0, theme.panel);
                let back = ui.painter().add(Shape::Noop);
                page.show(ui, &wish.frame, back);
            });
            let shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
            let mut picture = spare.try_recv().unwrap_or_default();
            picture.resize(width as usize * height as usize * 4, 0);
            // SAFETY: The context is current on this thread, and the picture has room for all.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.frame));
                painter.paint_and_update_textures(
                    pixels,
                    output.pixels_per_point,
                    &shapes,
                    &mut output.textures_delta,
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.frame));
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                gl.read_pixels(
                    0,
                    0,
                    width as i32,
                    height as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    PixelPackData::Slice(Some(&mut picture)),
                );
            }
            // The encoder gave up.
            if frames.send(picture).is_err() {
                break;
            }
            let (told, over) =
                (page.reel.as_ref()).map_or((0.0, true), |reel| (reel.told, reel.over));
            whole = over;
            if over || !tell(told.min(0.99)) {
                break;
            }
        }
        drop(frames);
        let encoded = encoding.join();
        encoded.map_err(|_| "The encoder ended early".to_owned())??;
        if whole {
            Ok(())
        } else {
            Err("The recording was stopped".to_owned())
        }
    });
    page.rest();
    drop(page);
    target.delete(gl);
    painter.destroy();
    drawn.map(|()| recording)
}

/// Turns rows of colours, the lowest first, into the brightness of each pixel and then the two
/// colour differences of every four, as BT.709 has them for video.
fn to_planes(picture: &[u8], [width, height]: [u32; 2], planes: &mut Vec<u8>) {
    let (width, height) = (width as usize, height as usize);
    planes.resize(width * height * 3 / 2, 0);
    let (bright, tint) = planes.split_at_mut(width * height);
    let row = |y: usize| {
        let start = (height - 1 - y) * width * 4;
        &picture[start..start + width * 4]
    };
    for (y, line) in bright.chunks_exact_mut(width).enumerate() {
        for (pixel, out) in row(y).as_chunks::<4>().0.iter().zip(line) {
            let [r, g, b, _] = pixel.map(i32::from);
            *out = ((11_966 * r + 40_254 * g + 4_064 * b + (16 << 16) + 32_768) >> 16) as u8;
        }
    }
    for (y, line) in tint.chunks_exact_mut(width).enumerate() {
        let (above, below) = (row(y * 2), row(y * 2 + 1));
        let fours = above
            .as_chunks::<8>()
            .0
            .iter()
            .zip(below.as_chunks::<8>().0);
        for ((above, below), out) in fours.zip(line.as_chunks_mut::<2>().0) {
            let sum = |part: usize| {
                [above[part], above[part + 4], below[part], below[part + 4]]
                    .map(i32::from)
                    .iter()
                    .sum::<i32>()
            };
            let [r, g, b] = [sum(0), sum(1), sum(2)];
            let level = (128 << 18) + (1 << 17);
            *out = [
                ((-6_596 * r - 22_189 * g + 28_784 * b + level) >> 18) as u8,
                ((28_784 * r - 26_145 * g - 2_639 * b + level) >> 18) as u8,
            ];
        }
    }
}

#[cfg(test)]
mod tests;
