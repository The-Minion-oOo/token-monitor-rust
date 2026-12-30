use super::native::HWND;
use super::{appearance::Palette, file_picker};
use crate::desktop_look::rows::{note_row, text_width};
use crate::{atomic_file, desktop_import};
use eframe::egui::{self, Color32, ColorImage, Context, Painter, Rect, TextureHandle, Ui};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits};
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::{fs, thread};

const MAX_SOURCE_BYTES: u64 = 12 * 1024 * 1024;
const MAX_SAVED_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SAVED_EDGE: u32 = 2000;
const MAX_INPUT_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;
const FILE_NAME: &str = "background-image.png";

pub(super) struct BackgroundImage {
    path: PathBuf,
    load_on_show: bool,
    texture: Option<TextureHandle>,
    pending: Option<Receiver<io::Result<Option<ColorImage>>>>,
    failed: bool,
}

impl BackgroundImage {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            path: root.join(FILE_NAME),
            load_on_show: true,
            texture: None,
            pending: None,
            failed: false,
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        if std::mem::take(&mut self.load_on_show) {
            match fs::symlink_metadata(&self.path) {
                Ok(_) => self.start(ctx, |path| {
                    desktop_import::read_local_file(path, MAX_SAVED_BYTES)?
                        .map(|bytes| decode(&bytes, MAX_SAVED_EDGE).map(color_image))
                        .transpose()
                }),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(_) => self.failed = true,
            }
        }
        let Some(pending) = &self.pending else {
            return;
        };
        match pending.try_recv() {
            Ok(Ok(image)) => {
                self.texture = image.map(|image| {
                    ctx.load_texture(
                        "windows-background-photo",
                        image,
                        egui::TextureOptions::LINEAR,
                    )
                });
                self.pending = None;
            }
            Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                self.failed = true;
                self.pending = None;
            }
            Err(TryRecvError::Empty) => (),
        }
    }

    fn start(
        &mut self,
        ctx: &Context,
        operation: impl FnOnce(&Path) -> io::Result<Option<ColorImage>> + Send + 'static,
    ) {
        let (send, receive) = mpsc::channel();
        let path = self.path.clone();
        let ctx = ctx.clone();
        self.failed = false;
        match thread::Builder::new().spawn(move || {
            let _ = send.send(operation(&path));
            ctx.request_repaint();
        }) {
            Ok(_) => self.pending = Some(receive),
            Err(_) => self.failed = true,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.texture.is_some()
    }

    pub(super) fn settings(&mut self, ui: &mut Ui, owner: HWND) {
        let language = crate::desktop_locale::language(ui);
        use crate::desktop_locale::Text;

        let (choose, remove_label) = (
            language.text(Text::ChooseBackgroundImage),
            language.text(Text::RemoveBackgroundImage),
        );
        let removable = self.active() || self.failed;
        let mut width = text_width(ui, choose) + 20.0;
        if removable {
            width += text_width(ui, remove_label) + 26.0;
        }
        let status = language.text(if self.pending.is_some() {
            Text::LoadingBackgroundImage
        } else if self.failed {
            Text::BackgroundImageUnavailable
        } else if self.active() {
            Text::BackgroundImageReady
        } else {
            Text::NoBackgroundImage
        });
        note_row(
            ui,
            language.text(Text::BackgroundImage),
            status,
            width,
            |ui| {
                let available = self.pending.is_none();
                if ui
                    .add_enabled(available, egui::Button::new(choose))
                    .clicked()
                    && let Some(source) = file_picker::choose(
                        owner,
                        choose,
                        language.text(Text::BackgroundImage),
                        "*.png;*.jpg;*.jpeg",
                    )
                {
                    self.start(ui.ctx(), move |destination| {
                        import(&source, destination).map(Some)
                    });
                }
                if removable
                    && ui
                        .add_enabled(available, egui::Button::new(remove_label))
                        .clicked()
                {
                    self.failed = remove(&self.path).is_err();
                    if !self.failed {
                        self.texture = None;
                    }
                }
            },
        );
    }

    /// `corners` says how round the window is that it fills.
    pub(super) fn paint(
        &self,
        painter: &Painter,
        rect: Rect,
        palette: Palette,
        opacity: u8,
        corners: u8,
    ) {
        let Some(texture) = &self.texture else {
            return;
        };
        if opacity == 0 || !rect.is_positive() {
            return;
        }
        let painter = painter.with_clip_rect(rect);
        let opacity = f32::from(opacity) / 100.0;
        let tint = 0.18 * opacity;
        // Compose the theme tint over the image while keeping the combined image layer at the
        // saved opacity. The main window's material stays below both draws.
        let image_alpha = (255.0 * (opacity - tint) / (1.0 - tint)).round() as u8;
        let tinted = Color32::from_white_alpha(image_alpha);
        let picture = egui::epaint::RectShape::filled(rect, corners, tinted);
        let part = cover_uv(rect, texture.resolution_vec2());
        painter.add(picture.with_texture(texture.id(), part));
        painter.rect_filled(
            rect,
            corners,
            palette.panel_fill((tint * 255.0).round() as u8),
        );
    }
}

pub(super) fn decode(bytes: &[u8], max_edge: u32) -> io::Result<DynamicImage> {
    let format = image::guess_format(bytes).map_err(io::Error::other)?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(io::Error::other)?;
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > MAX_PIXELS
        || decoder.total_bytes() > MAX_DECODE_BYTES
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let orientation = decoder.orientation().map_err(io::Error::other)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn import(source: &Path, destination: &Path) -> io::Result<ColorImage> {
    let bytes = desktop_import::read_local_file(source, MAX_SOURCE_BYTES)?
        .ok_or(io::ErrorKind::NotFound)?;
    let image = decode(&bytes, MAX_INPUT_EDGE)?;
    let image = if image.width().max(image.height()) > MAX_SAVED_EDGE {
        image.resize(
            MAX_SAVED_EDGE,
            MAX_SAVED_EDGE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        image
    };
    let pixels = image.into_rgba8();
    let mut png = BoundedPng(Vec::new());
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
    atomic_file::write(destination, &png.0)?;
    Ok(ColorImage::from_rgba_unmultiplied(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    ))
}

pub(super) fn color_image(image: DynamicImage) -> ColorImage {
    let pixels = image.into_rgba8();
    ColorImage::from_rgba_unmultiplied(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    )
}

struct BoundedPng(Vec<u8>);

impl Write for BoundedPng {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(data.len()) as u64 > MAX_SAVED_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn cover_uv(rect: Rect, size: egui::Vec2) -> Rect {
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let visible = rect.size() / (size * scale);
    Rect::from_center_size(egui::pos2(0.5, 0.5), visible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_uses_a_private_copy_and_preserves_it_on_error() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("chosen.jpg");
        let destination = root.path().join(FILE_NAME);
        image::RgbImage::from_pixel(12, 8, image::Rgb([120, 40, 90]))
            .save(&original)
            .unwrap();
        let imported = import(&original, &destination).unwrap();
        fs::remove_file(&original).unwrap();
        let bytes = fs::read(&destination).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::Png);
        assert_eq!(
            color_image(decode(&bytes, MAX_SAVED_EDGE).unwrap()).pixels(),
            imported.pixels()
        );
        fs::write(&original, b"invalid replacement").unwrap();
        assert!(import(&original, &destination).is_err());
        assert_eq!(fs::read(&destination).unwrap(), bytes);
        remove(&destination).unwrap();
        remove(&destination).unwrap();
        assert!(original.is_file());
    }

    #[test]
    fn jpeg_orientation_is_applied_to_the_saved_pixels() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("portrait.jpg");
        let destination = root.path().join(FILE_NAME);
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(fs::File::create(&source).unwrap());
        // Little-endian TIFF header followed by one SHORT entry for EXIF orientation 6.
        encoder
            .set_exif_metadata(
                b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
            )
            .unwrap();
        let pixels = image::RgbImage::from_pixel(12, 8, image::Rgb([100, 30, 75]));
        encoder.encode_image(&pixels).unwrap();
        let imported = import(&source, &destination).unwrap();
        assert_eq!(imported.resolution(), [8, 12]);
        let saved = decode(&fs::read(destination).unwrap(), MAX_SAVED_EDGE).unwrap();
        assert_eq!((saved.width(), saved.height()), (8, 12));
    }

    #[test]
    fn selected_image_rejects_a_file_symlink() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("original.png");
        let selected = root.path().join("selected.png");
        let destination = root.path().join(FILE_NAME);
        image::RgbImage::from_pixel(12, 8, image::Rgb([120, 40, 90]))
            .save(&original)
            .unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_file(&original, &selected) {
            use windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD;
            assert_eq!(error.raw_os_error(), Some(ERROR_PRIVILEGE_NOT_HELD as i32));
            return;
        }
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(&original, &selected).unwrap();
        // Unix answers with an error of its own for a link.
        let refused = import(&selected, &destination).unwrap_err();
        assert!(cfg!(not(windows)) || refused.kind() == io::ErrorKind::InvalidInput);
        assert!(!destination.exists());
    }

    #[test]
    fn snapshot_resizes_and_center_crops_to_cover() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("wide.png");
        let destination = root.path().join(FILE_NAME);
        image::RgbaImage::from_pixel(2100, 20, image::Rgba([2, 4, 8, 255]))
            .save(&source)
            .unwrap();
        let imported = import(&source, &destination).unwrap();
        assert_eq!(imported.resolution(), [MAX_SAVED_EDGE as usize, 19]);
        assert!(decode(&fs::read(&source).unwrap(), MAX_SAVED_EDGE).is_err());

        let bounds = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        assert_eq!(
            cover_uv(bounds, egui::vec2(200.0, 100.0)),
            Rect::from_min_max(egui::pos2(0.25, 0.0), egui::pos2(0.75, 1.0)),
        );
    }
}
