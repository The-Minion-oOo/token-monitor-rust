//! The icon chosen for a service of one's own. A record holds a small PNG, as in Javis, so
//! nothing opens the chosen file again and no other device ever sees it.

use super::background_image;
use crate::desktop_import;
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, Ui};
use image::{ImageEncoder, RgbaImage, imageops};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

const MAX_SOURCE_BYTES: u64 = 1024 * 1024;
const MAX_PNG_EDGE: u32 = 4096;
const SIZE: u32 = 64;
const PREFIX: &str = "data:image/png;base64,";
/// The longest text a record may hold, as in Javis.
const MAX_LENGTH: usize = 24 * 1024;

/// A small drawing can repeat its shapes so often that it takes minutes.
const PATIENCE: Duration = Duration::from_secs(5);
pub(super) const REFUSED: &str =
    "Choose a valid PNG or SVG up to 1 MB. PNG images can be at most 4,096 × 4,096 pixels.";
const TOO_SLOW: &str = "Reading this file takes too long. Choose a simpler drawing.";

/// A chosen file that is read on a thread of its own, so the window never waits for it.
pub(super) struct Reading {
    answer: Receiver<io::Result<String>>,
    since: Instant,
}

impl Reading {
    pub(super) fn start(path: PathBuf, ctx: &egui::Context) -> io::Result<Self> {
        let (sender, answer) = channel();
        let (viewport, ctx) = (ctx.viewport_id(), ctx.clone());
        thread::Builder::new()
            .name("service-icon".into())
            // The library follows up to 1,024 levels of groups.
            .stack_size(16 << 20)
            .spawn(move || {
                let _ = sender.send(import(&path));
                ctx.request_repaint_of(viewport);
            })?;
        let since = Instant::now();
        Ok(Self { answer, since })
    }

    /// The icon once it is read, or what to say instead.
    pub(super) fn poll(&self, ctx: &egui::Context) -> Option<Result<String, &'static str>> {
        match self.answer.try_recv() {
            Ok(icon) => Some(icon.map_err(|_| REFUSED)),
            Err(TryRecvError::Disconnected) => Some(Err(REFUSED)),
            Err(TryRecvError::Empty) => {
                let left = PATIENCE.saturating_sub(self.since.elapsed());
                if left.is_zero() {
                    return Some(Err(TOO_SLOW));
                }
                ctx.request_repaint_after(left);
                None
            }
        }
    }

    /// A file that has been read for this long.
    #[cfg(test)]
    pub(super) fn waiting(
        elapsed: Duration,
    ) -> (std::sync::mpsc::Sender<io::Result<String>>, Self) {
        let (sender, answer) = channel();
        let since = Instant::now() - elapsed;
        (sender, Self { answer, since })
    }
}

/// Reads a PNG or an SVG and returns it as the text for a record.
fn import(path: &Path) -> io::Result<String> {
    let bytes =
        desktop_import::read_local_file(path, MAX_SOURCE_BYTES)?.ok_or(io::ErrorKind::NotFound)?;
    let kind = path.extension().unwrap_or_default().to_ascii_lowercase();
    let image = match kind.to_str() {
        Some("png") => read_png(&bytes)?,
        Some("svg") => draw_svg(&bytes)?,
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&image, SIZE, SIZE, image::ExtendedColorType::Rgba8)
        .map_err(io::Error::other)?;
    let text = format!("{PREFIX}{}", STANDARD.encode(png));
    if text.len() > MAX_LENGTH {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(text)
}

/// The icon in a PNG or an SVG file, which belongs to an app of this computer.
#[cfg(target_os = "linux")]
pub(super) fn file_image(path: &Path) -> Option<ColorImage> {
    let bytes = std::fs::read(path).ok()?;
    if path.extension().is_some_and(|kind| kind == "svg") {
        let image = draw_svg(&bytes).ok()?;
        return Some(ColorImage::from_rgba_unmultiplied(
            [SIZE as usize; 2],
            &image,
        ));
    }
    png_image(&bytes)
}

#[cfg(not(windows))]
pub(super) fn png_image(bytes: &[u8]) -> Option<ColorImage> {
    let image = read_png(bytes).ok()?;
    Some(ColorImage::from_rgba_unmultiplied(
        [SIZE as usize; 2],
        &image,
    ))
}

/// The picture in an icon file of macOS that is closest to what is shown.
#[cfg(any(target_os = "macos", test))]
pub(super) fn icns_picture(file: &[u8]) -> Option<&[u8]> {
    let word = |at: usize| Some(u32::from_be_bytes(file.get(at..at + 4)?.try_into().ok()?));
    if !file.starts_with(b"icns") {
        return None;
    }
    let mut at = 8;
    let mut found: Option<(usize, &[u8])> = None;
    while let Some(length) = word(at + 4).filter(|length| *length >= 8) {
        let kind = &file[at..at + 4];
        let picture = file.get(at + 8..at + length as usize)?;
        // 64, 128, 256, 512, 1024 and 32 pixels, in the order they are wanted.
        let kinds: [&[u8]; 8] = [
            b"ic12", b"ic07", b"ic13", b"ic08", b"ic14", b"ic09", b"ic10", b"ic11",
        ];
        if let Some(rank) = kinds.iter().position(|known| *known == kind)
            && picture.starts_with(b"\x89PNG")
            && found.is_none_or(|(best, _)| rank < best)
        {
            found = Some((rank, picture));
        }
        at += length as usize;
    }
    found.map(|(_, picture)| picture)
}

fn read_png(bytes: &[u8]) -> io::Result<RgbaImage> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let image = background_image::decode(bytes, MAX_PNG_EDGE)?;
    let image = image.resize(SIZE, SIZE, imageops::FilterType::Triangle);
    let image = image.into_rgba8();
    let mut icon = RgbaImage::new(SIZE, SIZE);
    let edge = |length: u32| i64::from((SIZE - length) / 2);
    let (x, y) = (edge(image.width()), edge(image.height()));
    imageops::replace(&mut icon, &image, x, y);
    Ok(icon)
}

/// Draws the shapes of an SVG. The library knows no scripts, and it is built without fonts and
/// without pictures inside a drawing. It gets no file that a drawing names, so the drawing can't
/// reach anything outside itself.
fn draw_svg(bytes: &[u8]) -> io::Result<RgbaImage> {
    use resvg::{tiny_skia, usvg};
    let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
    let mut inside = usvg::Resolvers::default();
    inside.image_href.resolve_string = Box::new(|_, _, _| None);
    let tree =
        usvg::Tree::from_str(text, &usvg::Options::default(), &inside).map_err(io::Error::other)?;
    let size = tree.size();
    let scale = SIZE as f32 / size.width().max(size.height());
    let edge = |length: f32| (SIZE as f32 - length * scale) / 2.0;
    let place = tiny_skia::Transform::from_scale(scale, scale)
        .post_translate(edge(size.width()), edge(size.height()));
    let mut pixels = tiny_skia::Pixmap::new(SIZE, SIZE).ok_or(io::ErrorKind::InvalidData)?;
    resvg::render(&tree, place, &mut pixels.as_mut());
    if pixels.pixels().iter().all(|pixel| pixel.alpha() == 0) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    RgbaImage::from_raw(SIZE, SIZE, pixels.take_demultiplied())
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// The pixels of an icon from a record, which may come from another device.
fn read(icon: &str) -> Option<RgbaImage> {
    let encoded = icon.strip_prefix(PREFIX)?;
    if icon.len() > MAX_LENGTH {
        return None;
    }
    let png = STANDARD.decode(encoded).ok()?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let image = background_image::decode(&png, SIZE).ok()?;
    let image = image.into_rgba8();
    (image.dimensions() == (SIZE, SIZE)).then_some(image)
}

/// Draws the icon, in one `ink` when it is monochrome. Returns whether there is one.
pub(super) fn paint(ui: &Ui, rect: Rect, icon: &str, monochrome: bool, ink: Color32) -> bool {
    if icon.is_empty() {
        return false;
    }
    let ctx = ui.ctx();
    let id = egui::Id::unique(("service-icon", icon, monochrome));
    let known: Option<Option<TextureHandle>> = ctx.data(|data| data.get_temp(id));
    let texture = known.unwrap_or_else(|| {
        let texture = read(icon).map(|image| {
            let size = [SIZE as usize; 2];
            let pixels = if monochrome {
                let white = image
                    .pixels()
                    .map(|pixel| Color32::from_white_alpha(pixel[3]));
                ColorImage::new(size, white.collect())
            } else {
                ColorImage::from_rgba_unmultiplied(size, &image)
            };
            ctx.load_texture("service-icon", pixels, egui::TextureOptions::LINEAR)
        });
        ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let Some(texture) = texture else { return false };
    let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    let tint = if monochrome { ink } else { Color32::WHITE };
    ui.painter().image(texture.id(), rect, whole, tint);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(shapes: &str) -> io::Result<RgbaImage> {
        let head = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 32 16">"#;
        draw_svg(format!("{head}{shapes}</svg>").as_bytes())
    }

    #[test]
    fn an_icon_file_of_macos_has_several_pictures() {
        let part = |kind: &[u8; 4], data: &[u8]| {
            [&kind[..], &(data.len() as u32 + 8).to_be_bytes(), data].concat()
        };
        let png = |name: &str| [b"\x89PNG", name.as_bytes()].concat();
        let parts = [
            part(b"TOC ", b"list"),
            part(b"ic09", &png("512")),
            part(b"ic07", &png("128")),
            part(b"ic12", b"not a png"),
            part(b"ic08", &png("256")),
        ]
        .concat();
        let file = [b"icns\0\0\0\0", &parts[..]].concat();
        assert_eq!(icns_picture(&file), Some(&png("128")[..]));
        assert_eq!(icns_picture(b"icns\0\0\0\0"), None);
        assert_eq!(icns_picture(&file[..file.len() - 1]), None);
        assert_eq!(icns_picture(b"png"), None);
    }

    #[test]
    fn a_picture_or_a_drawing_becomes_a_small_centered_icon() {
        let folder = tempfile::tempdir().unwrap();
        let wide = RgbaImage::from_pixel(200, 100, image::Rgba([10, 200, 30, 255]));
        let png = folder.path().join("wide.PNG");
        wide.save_with_format(&png, image::ImageFormat::Png)
            .unwrap();
        let drawing = folder.path().join("wide.svg");
        let text = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16"><rect width="32" height="16" fill="#0ac81e"/></svg>"##;
        std::fs::write(&drawing, text).unwrap();
        for path in [png, drawing] {
            let icon = import(&path).unwrap();
            // What Javis checks before it keeps an icon.
            assert!(icon.starts_with("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABA"));
            let icon = read(&icon).unwrap();
            assert_eq!(icon.get_pixel(32, 32).0, [10, 200, 30, 255]);
            assert_eq!(icon.get_pixel(32, 4).0[3], 0);
        }
    }

    #[test]
    fn other_files_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str, bytes: &[u8]| {
            let path = folder.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            import(&path)
        };
        assert!(path("a.jpg", b"\xff\xd8\xff").is_err());
        assert!(path("a.png", b"\xff\xd8\xff").is_err());
        assert!(path("a.svg", b"<html/>").is_err());
        assert!(path("a.svg", b"\x1f\x8b\x08").is_err());
        assert!(path("large.svg", &vec![b' '; 1024 * 1024 + 1]).is_err());
        for icon in [
            "",
            "https://example.com/a.png",
            "data:image/png;base64,AAAA",
        ] {
            assert!(read(icon).is_none(), "{icon}");
        }
    }

    #[test]
    fn repeated_shapes_are_read_beside_the_window_up_to_a_limit() {
        let folder = tempfile::tempdir().unwrap();
        // Every group holds the one before it several times.
        let nested = |levels: usize, copies: usize| {
            let mut shapes =
                r##"<g id="g0"><rect width="32" height="16" fill="#00f"/></g>"##.to_owned();
            for level in 1..=levels {
                let below = format!(r##"<use href="#g{}"/>"##, level - 1).repeat(copies);
                shapes += &format!(r##"<g id="g{level}">{below}</g>"##);
            }
            let head = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16">"#;
            let path = folder.path().join(format!("{levels}-{copies}.svg"));
            std::fs::write(&path, format!("{head}{shapes}</svg>")).unwrap();
            path
        };
        let deep = folder.path().join("deep.svg");
        let [open, close] = ["<g opacity=\"0.999\">", "</g>"].map(|tag| tag.repeat(1000));
        let shapes = format!(r##"{open}<rect width="32" height="16" fill="#00f"/>{close}"##);
        let head = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16">"#;
        std::fs::write(&deep, format!("{head}{shapes}</svg>")).unwrap();
        let ctx = egui::Context::default();
        for (path, works) in [
            (deep, true),
            (nested(3, 3), true),
            // Ten billion rectangles.
            (nested(10, 10), false),
            // More levels than the library follows.
            (nested(5000, 1), false),
        ] {
            let reading = Reading::start(path.clone(), &ctx).unwrap();
            let icon = reading
                .answer
                .recv_timeout(Duration::from_secs(300))
                .unwrap();
            assert_eq!(icon.is_ok(), works, "{}", path.display());
        }
    }

    #[test]
    fn a_file_that_takes_too_long_is_given_up() {
        let ctx = egui::Context::default();
        let (sender, reading) = Reading::waiting(Duration::ZERO);
        assert!(reading.poll(&ctx).is_none());
        sender.send(Ok("icon".into())).unwrap();
        assert_eq!(reading.poll(&ctx), Some(Ok("icon".into())));
        let (sender, reading) = Reading::waiting(PATIENCE);
        assert_eq!(reading.poll(&ctx), Some(Err(TOO_SLOW)));
        drop(sender);
        assert_eq!(reading.poll(&ctx), Some(Err(REFUSED)));
    }

    #[test]
    fn a_drawing_neither_runs_scripts_nor_reads_other_files() {
        let folder = tempfile::tempdir().unwrap();
        let other = folder.path().join("other.png");
        let red = RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
        red.save(&other).unwrap();
        let link = other.display().to_string().replace('\\', "/");
        // The library opens other drawings itself, even when it is built without pictures.
        let drawing = folder.path().join("other.svg");
        let shape = r##"<rect width="32" height="16" fill="#f00"/>"##;
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{shape}</svg>"#);
        std::fs::write(&drawing, text).unwrap();
        for link in [
            drawing.display().to_string(),
            link.clone(),
            format!("file:///{link}"),
            "http://127.0.0.1:9/a.png".into(),
        ] {
            let shapes = format!(
                r##"<script>document.documentElement.remove()</script>
                <image width="32" height="16" href="{link}" xlink:href="{link}"/>
                <use href="{link}#a"/><rect width="16" height="16" fill="#00f"/>"##
            );
            let icon = svg(&shapes).unwrap();
            assert_eq!(icon.get_pixel(16, 32).0, [0, 0, 255, 255]);
            assert_eq!(icon.get_pixel(48, 32).0[3], 0);
        }
        // Nothing is left to show without the picture.
        assert!(svg(&format!(r#"<image width="32" height="16" href="{link}"/>"#)).is_err());
    }
}
