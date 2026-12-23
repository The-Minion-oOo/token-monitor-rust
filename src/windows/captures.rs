//! Pictures of the main window and the Dashboard for benchmark runs with a generated profile.

use super::{BenchmarkEvent, emit_benchmark};
use eframe::egui::{self, Context, ViewportId};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageResult};
use std::fs::File;
use std::path::{Path, PathBuf};

/// The right to save a frame. Only `new` makes one, and only for a benchmark run, so the
/// app has no way to save a picture without `--benchmark`.
pub(super) struct Captures(());

impl Captures {
    pub(super) fn new(benchmark: bool) -> Option<Self> {
        benchmark.then_some(Self(()))
    }

    /// Saves the next frame as a PNG in a new file. It reads the app's own frame, so the
    /// window needs neither focus nor a place on the active desktop.
    pub(super) fn save(&self, ctx: &Context, window: ViewportId, path: PathBuf) {
        let save = egui::ScreenshotCallback::new(move |frame| {
            let size = [frame.width() as u32, frame.height() as u32];
            let saved = write(&path, frame.as_raw(), size);
            emit_benchmark(BenchmarkEvent::Captured {
                size: saved.is_ok().then_some(size),
            });
        });
        ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Screenshot(save));
        ctx.request_repaint_of(window);
    }
}

fn write(path: &Path, pixels: &[u8], [width, height]: [u32; 2]) -> ImageResult<()> {
    let file = File::create_new(path)?;
    PngEncoder::new(file).write_image(pixels, width, height, ExtendedColorType::Rgba8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_benchmark_run_can_save_a_frame() {
        let ctx = Context::default();
        let commands = |benchmark| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                if let Some(captures) = Captures::new(benchmark) {
                    captures.save(ui.ctx(), ViewportId::ROOT, "unused.png".into());
                }
            });
            output.textures_delta.clear();
            let root = &output.viewport_output[&egui::ViewportId::ROOT];
            let screenshot = |command: &&_| matches!(command, egui::ViewportCommand::Screenshot(_));
            root.commands.iter().filter(screenshot).count()
        };
        assert_eq!(commands(false), 0);
        assert_eq!(commands(true), 1);
    }

    #[test]
    fn a_capture_never_replaces_a_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("frame.png");
        write(&path, &[255; 16], [2, 2]).unwrap();
        assert_eq!(image::image_dimensions(&path).unwrap(), (2, 2));
        let saved = std::fs::read(&path).unwrap();
        assert!(write(&path, &[0; 4], [1, 1]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        std::fs::write(&path, "notes").unwrap();
        assert!(write(&path, &[0; 4], [1, 1]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"notes");
    }
}
