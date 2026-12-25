//! Installed system fonts for the desktop windows. Hack is used when a file is missing.

use super::fallback::{Fallback, Order};
use crate::desktop_locale::Language;
use eframe::egui::epaint::text::{Blob, VariationCoords};
use eframe::egui::{
    Context, FontData, FontDefinitions, FontFamily, FontId, RichText, Style, TextStyle, Ui,
};
#[cfg(windows)]
use eframe::egui::{Pos2, pos2};
use skrifa::MetadataProvider;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const BOLD: &str = "bold";
const DISPLAY: &str = "display";
/// The Dashboard's text. Its bold text uses the display face.
const SANS: &str = "sans";
pub(super) const TRANSLATIONS: &str = "translations";
/// Consolas keeps its line gap under the text, which would sit high in every row.
pub(super) const LOWERED: f32 = 0.1;
/// Has arrows and shapes that the system fonts lack.
const HACK: &[u8] = include_bytes!("fonts/Hack-Regular.ttf");

/// A file, the face inside it and a weight for variable fonts.
#[derive(Clone, Copy)]
pub(super) struct Face(pub &'static str, pub u32, pub Option<f32>);

#[cfg(windows)]
const FACES: [(&str, &[Face]); 4] = [
    ("interface", &[Face("consola.ttf", 0, None)]),
    (BOLD, &[Face("consolab.ttf", 0, None)]),
    (
        DISPLAY,
        &[Face("seguisb.ttf", 0, None), Face("segoeuib.ttf", 0, None)],
    ),
    (SANS, &[Face("segoeui.ttf", 0, None)]),
];
#[cfg(target_os = "macos")]
const FACES: [(&str, &[Face]); 4] = [
    (
        "interface",
        &[Face("SFNSMono.ttf", 0, None), Face("Menlo.ttc", 0, None)],
    ),
    (
        BOLD,
        &[
            Face("SFNSMono.ttf", 0, Some(700.0)),
            Face("Menlo.ttc", 1, None),
        ],
    ),
    (DISPLAY, &[Face("SFNS.ttf", 0, Some(500.0))]),
    (SANS, &[Face("SFNS.ttf", 0, Some(400.0))]),
];
#[cfg(target_os = "linux")]
const FACES: [(&str, &[Face]); 4] = [
    (
        "interface",
        &[
            Face("truetype/liberation/LiberationMono-Regular.ttf", 0, None),
            Face("liberation-mono/LiberationMono-Regular.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSansMono.ttf", 0, None),
        ],
    ),
    (
        BOLD,
        &[
            Face("truetype/liberation/LiberationMono-Bold.ttf", 0, None),
            Face("liberation-mono/LiberationMono-Bold.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSansMono-Bold.ttf", 0, None),
        ],
    ),
    (
        DISPLAY,
        &[
            Face("truetype/liberation/LiberationSans-Bold.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSans-Bold.ttf", 0, None),
        ],
    ),
    (
        SANS,
        &[
            Face("truetype/liberation/LiberationSans-Regular.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSans.ttf", 0, None),
        ],
    ),
];

/// Larger than any of the faces above.
const LIMIT: u64 = 32 << 20;

#[cfg(windows)]
fn folder() -> Option<PathBuf> {
    crate::usage::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Fonts)
}
#[cfg(target_os = "macos")]
fn folder() -> Option<PathBuf> {
    Some("/System/Library/Fonts".into())
}
#[cfg(target_os = "linux")]
fn folder() -> Option<PathBuf> {
    Some("/usr/share/fonts".into())
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= LIMIT).then_some(bytes)
}

/// egui panics on a face it cannot parse, so this reads the face the same way first and
/// checks that every table is in the file.
pub(super) fn intact(bytes: &[u8], index: u32) -> Option<skrifa::FontRef<'_>> {
    let font = skrifa::FontRef::from_index(bytes, index).ok()?;
    let complete = font.table_directory().table_records().iter().all(|table| {
        let end = u64::from(table.offset()) + u64::from(table.length());
        end <= bytes.len() as u64
    });
    let size = skrifa::instance::Size::unscaled();
    let metrics = font.metrics(size, skrifa::instance::LocationRef::default());
    let sized = metrics.units_per_em > 0 && metrics.ascent > metrics.descent;
    (complete && sized).then_some(font)
}

/// Whether an intact face can draw `letter`.
pub(super) fn usable(bytes: &[u8], index: u32, letter: char) -> bool {
    intact(bytes, index).is_some_and(|font| {
        let glyph = font.charmap().map(letter);
        glyph.is_some_and(|glyph| font.outline_glyphs().get(glyph).is_some())
    })
}

fn load(folder: &Path, face: &Face) -> Option<FontData> {
    let bytes = read(&folder.join(face.0)).filter(|bytes| usable(bytes, face.1, 'n'))?;
    Some(font_data(Arc::new(bytes), face))
}

pub(super) fn font_data(bytes: Blob, face: &Face) -> FontData {
    let mut data = FontData::from_blob(bytes, face.1);
    if face.0.starts_with("consola") {
        data.tweak.y_offset_factor = LOWERED;
    }
    if let Some(weight) = face.2 {
        data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
    }
    data
}

/// Changes the fonts to those for `translations`, the glyphs of a language no other font covers.
/// Other text falls back to installed fonts, those for the reader's own `languages` first.
pub(crate) fn install(ctx: &Context, translations: Option<&'static [u8]>, languages: &[Language]) {
    let sans = has(ctx, SANS);
    let mut fonts = definitions_in(&folder().unwrap_or_default(), translations);
    if sans {
        add_sans(&mut fonts, &folder().unwrap_or_default());
    }
    ctx.set_fonts(fonts);
    let folder = folder().unwrap_or_default();
    let fallback = Arc::new(Fallback::new(folder, languages, translations.is_some()));
    ctx.set_font_providers(vec![fallback.clone()]);
    ctx.add_plugin(Order(fallback.clone()));
    ctx.with_plugin(|order: &mut Order| order.0 = fallback);
}

/// Loads the Dashboard's text, which no other window needs.
pub(crate) fn install_sans(ctx: &Context) {
    if !has(ctx, SANS) {
        // The faces already in use are shared, not read again.
        let mut fonts = ctx.fonts(|fonts| fonts.definitions().clone());
        add_sans(&mut fonts, &folder().unwrap_or_default());
        ctx.set_fonts(fonts);
    }
}

pub(super) fn definitions_in(
    folder: &Path,
    translations: Option<&'static [u8]>,
) -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let mut shared = Vec::new();
    for (name, bytes) in [("Hack", Some(HACK)), (TRANSLATIONS, translations)] {
        if let Some(bytes) = bytes {
            let data = Arc::new(FontData::from_static(bytes));
            fonts.font_data.insert(name.into(), data);
            shared.push(name.to_owned());
        }
    }
    for default in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(default, shared.clone());
    }
    for (name, faces) in FACES.into_iter().filter(|(name, _)| *name != SANS) {
        let Some(data) = faces.iter().find_map(|face| load(folder, face)) else {
            continue;
        };
        fonts.font_data.insert(name.into(), Arc::new(data));
        let mut family = shared.clone();
        family.insert(0, name.into());
        if name == "interface" {
            shared.clone_from(&family);
            for default in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.insert(default, family.clone());
            }
        } else {
            fonts.families.insert(FontFamily::Name(name.into()), family);
        }
    }
    fonts
}

fn add_sans(fonts: &mut FontDefinitions, folder: &Path) {
    let faces = FACES.into_iter().find(|(name, _)| *name == SANS);
    let faces = faces.map_or(&[][..], |(_, faces)| faces);
    if let Some(data) = faces.iter().find_map(|face| load(folder, face)) {
        fonts.font_data.insert(SANS.into(), Arc::new(data));
        let mut family = fonts.families[&FontFamily::Proportional].clone();
        family.insert(0, SANS.into());
        fonts.families.insert(FontFamily::Name(SANS.into()), family);
    }
}

/// Whether the Latin letters of `family` are Consolas.
pub(super) fn latin_is_lowered(family: &FontFamily) -> bool {
    let other = matches!(family, FontFamily::Name(name) if matches!(&**name, SANS | DISPLAY));
    cfg!(windows) && !other
}

fn has(ctx: &Context, name: &str) -> bool {
    let family = FontFamily::Name(name.into());
    ctx.fonts(|fonts| fonts.definitions().families.contains_key(&family))
}

fn named(ctx: &Context, name: &str) -> FontFamily {
    if has(ctx, name) {
        FontFamily::Name(name.into())
    } else {
        FontFamily::Proportional
    }
}

/// The window's text at `size`, for text that is painted.
pub(crate) fn font(ui: &Ui, size: f32) -> FontId {
    FontId::new(scaled(ui, size), TextStyle::Body.resolve(ui.style()).family)
}

/// The window's bold text at `size`, for text that is painted.
pub(crate) fn bold_font(ui: &Ui, size: f32) -> FontId {
    let sans = matches!(font(ui, size).family, FontFamily::Name(name) if &*name == SANS);
    let family = named(ui, if sans { DISPLAY } else { BOLD });
    FontId::new(scaled(ui, size), family)
}

/// Lets go of the picture with every glyph drawn so far and draws those still in use again. It
/// only grows, so after large text it would keep its size.
#[cfg(windows)]
pub(crate) fn draw_glyphs_anew(ctx: &Context) {
    const TURN: &str = "turn";
    let mut fonts = ctx.fonts(|fonts| fonts.definitions().clone());
    // egui does nothing when the fonts are the same. No family has this one.
    if fonts.font_data.remove(TURN).is_none() {
        let unused = Arc::new(FontData::from_static(HACK));
        fonts.font_data.insert(TURN.into(), unused);
    }
    ctx.set_fonts(fonts);
    ctx.request_repaint();
}

/// The bold face that also draws the app's mark.
#[cfg(windows)]
pub(crate) fn mark_font(ctx: &Context) -> FontFamily {
    named(ctx, BOLD)
}

fn scale_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("text-scale")
}

/// Sets the factor of the chosen text size.
pub(crate) fn set_text_scale(ctx: &Context, factor: f32) {
    ctx.data_mut(|data| data.insert_temp(scale_id(), factor));
}

/// A size of the design in the chosen text size. It also fits the height of a row to its text.
pub(crate) fn scaled(ui: &Ui, points: f32) -> f32 {
    let factor = ui.data(|data| data.get_temp::<f32>(scale_id()));
    points * factor.unwrap_or(1.0)
}

/// `style` with proportional text, which the Dashboard window uses.
pub(crate) fn sans_style(ctx: &Context, style: &Style) -> Style {
    let family = named(ctx, SANS);
    let mut style = style.clone();
    for font in style.text_styles.values_mut() {
        font.family = family.clone();
    }
    style
}

/// Text in the real bold face. egui's own `strong` only changes the color.
pub(crate) fn bold(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .family(bold_font(ui, 0.0).family)
        .strong()
}

/// Large totals.
pub(crate) fn display(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).family(named(ui, DISPLAY)).strong()
}

/// The outline of `text` in the face of large totals as straight lines, for a font size of 1 with
/// the baseline at 0, and how wide the text is.
#[cfg(windows)]
pub(crate) fn outline(ctx: &Context, text: &str) -> (Vec<[Pos2; 2]>, f32) {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, OutlinePen};

    #[derive(Default)]
    struct Pen {
        lines: Vec<[Pos2; 2]>,
        shift: f32,
        start: Pos2,
        at: Pos2,
    }
    impl Pen {
        fn curve(&mut self, point: impl Fn(f32) -> Pos2) {
            for step in 1..=8 {
                let to = point(step as f32 / 8.0);
                self.lines.push([self.at, to]);
                self.at = to;
            }
        }
    }
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.at = pos2(self.shift + x, -y);
            self.start = self.at;
        }
        fn line_to(&mut self, x: f32, y: f32) {
            let to = pos2(self.shift + x, -y);
            self.lines.push([self.at, to]);
            self.at = to;
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            let points = [
                self.at,
                pos2(self.shift + cx, -cy),
                pos2(self.shift + x, -y),
            ];
            let curve = [
                points[0],
                points[0].lerp(points[1], 2.0 / 3.0),
                points[2].lerp(points[1], 2.0 / 3.0),
                points[2],
            ];
            self.curve(|t| cubic(curve, t));
        }
        fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
            let to = |x: f32, y: f32| pos2(self.shift + x, -y);
            let curve = [self.at, to(ax, ay), to(bx, by), to(x, y)];
            self.curve(|t| cubic(curve, t));
        }
        fn close(&mut self) {
            self.lines.push([self.at, self.start]);
            self.at = self.start;
        }
    }
    fn cubic(points: [Pos2; 4], t: f32) -> Pos2 {
        let [a, b, c] = [0, 1, 2].map(|at| points[at].lerp(points[at + 1], t));
        a.lerp(b, t).lerp(b.lerp(c, t), t)
    }

    let family = named(ctx, DISPLAY);
    let data = ctx.fonts(|fonts| {
        let fonts = fonts.definitions();
        let name = fonts.families.get(&family)?.first()?;
        fonts.font_data.get(name).cloned()
    });
    let mut pen = Pen::default();
    let font = data
        .as_ref()
        .and_then(|data| intact((*data.font).as_ref(), data.index));
    if let Some(font) = font {
        let (glyphs, map) = (font.outline_glyphs(), font.charmap());
        let metrics = font.glyph_metrics(Size::new(1.0), LocationRef::default());
        for glyph in text.chars().filter_map(|letter| map.map(letter)) {
            if let Some(shape) = glyphs.get(glyph) {
                let settings = DrawSettings::unhinted(Size::new(1.0), LocationRef::default());
                _ = shape.draw(settings, &mut pen);
            }
            pen.shift += metrics.advance_width(glyph).unwrap_or(0.0);
        }
    }
    (pen.lines, pen.shift)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::RawInput;

    /// Lays out and draws text with `bytes` as the only font.
    fn draw(bytes: Vec<u8>) {
        let mut fonts = FontDefinitions::empty();
        let data = Arc::new(FontData::from_owned(bytes));
        fonts.font_data.insert("face".into(), data);
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.insert(family, vec!["face".into()]);
        }
        let ctx = Context::default();
        ctx.set_fonts(fonts);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            ui.label("Tokens 0123456789 · fi");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_face_egui_cannot_use_is_skipped() {
        let root = tempfile::tempdir().unwrap();
        let load = |bytes: &[u8], index| {
            std::fs::write(root.path().join("face.ttf"), bytes).unwrap();
            load(root.path(), &Face("face.ttf", index, None)).is_some()
        };
        let whole = HACK.to_vec();
        assert!(load(&whole, 0));
        draw(whole.clone());

        for length in (0..600).chain((600..whole.len()).step_by(9973)) {
            assert!(!load(&whole[..length], 0), "{length} bytes");
        }
        assert!(!load(&whole, 1));
        assert!(!load(b"\0\x01\0\0", 0));
        assert!(!load(&[0xff; 4096], 0));
        assert!(!load(&vec![0; LIMIT as usize + 1], 0));
        let mut long = whole.clone();
        long.resize(LIMIT as usize + 1, 0);
        assert!(!load(&long, 0));
        std::fs::remove_file(root.path().join("face.ttf")).unwrap();
        assert!(super::load(root.path(), &Face("face.ttf", 0, None)).is_none());
        std::fs::create_dir(root.path().join("face.ttf")).unwrap();
        assert!(super::load(root.path(), &Face("face.ttf", 0, None)).is_none());

        // The window starts with Hack beside a header or half a file.
        let interface = FACES[0].1[0].0;
        let interface = root.path().join(interface);
        std::fs::create_dir_all(interface.parent().unwrap()).unwrap();
        for bytes in [&whole[..4], &whole[..whole.len() / 2], &whole[..]] {
            std::fs::write(&interface, bytes).unwrap();
            let fonts = definitions_in(root.path(), None);
            let complete = bytes.len() == whole.len();
            assert_eq!(fonts.font_data.contains_key("interface"), complete);
        }

        // Damage in the directory or in a table is either refused or drawn without a panic.
        let spots = (0..400).step_by(3);
        for spot in spots.chain((400..whole.len()).step_by(whole.len() / 60)) {
            let mut damaged = whole.clone();
            for byte in damaged.iter_mut().skip(spot).take(16) {
                *byte = !*byte;
            }
            if usable(&damaged, 0, 'n') {
                draw(damaged);
            }
        }
    }

    #[test]
    fn only_a_window_with_the_sans_style_changes_its_faces() {
        let ctx = Context::default();
        install(&ctx, None, &[]);
        assert!(!has(&ctx, SANS));
        install_sans(&ctx);
        // Another language keeps it.
        let installed = has(&ctx, SANS);
        install(
            &ctx,
            Some(include_bytes!("../desktop_locale/fonts/kr.otf")),
            &[],
        );
        assert_eq!(has(&ctx, SANS), installed);
        #[cfg(windows)]
        assert!(installed);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            assert_eq!(font(ui, 12.0), FontId::proportional(12.0));
            assert_eq!(bold_font(ui, 12.0).family, named(ui, BOLD));
            let sans = sans_style(ui.ctx(), ui.style());
            ui.set_style(sans);
            assert_eq!(font(ui, 12.0).family, named(ui, SANS));
            if font(ui, 12.0).family != FontFamily::Proportional {
                assert_eq!(bold_font(ui, 12.0).family, named(ui, DISPLAY));
            }
        });
        output.textures_delta.clear();
    }

    /// Every symbol in the interface needs a glyph, whichever of the fonts are installed.
    #[test]
    fn interface_symbols_have_glyphs() {
        let folder = folder().unwrap_or_default();
        let mut all = definitions_in(&folder, None);
        add_sans(&mut all, &folder);
        for fonts in [all.clone(), {
            let mut fonts = all;
            for family in fonts.families.values_mut() {
                family.retain(|name| !FACES.iter().any(|(face, _)| name == face));
            }
            fonts.families.retain(|_, names| !names.is_empty());
            fonts
        }] {
            let ctx = Context::default();
            ctx.set_fonts(fonts);
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                for family in [
                    FontFamily::Proportional,
                    FontFamily::Monospace,
                    named(ui, BOLD),
                    named(ui, SANS),
                ] {
                    let font = FontId::new(11.0, family);
                    let missing: String = "£¥·Σ–—’…‹›₩€₹↑→↓↺⇅−≈⌄◈◉●"
                        .chars()
                        .filter(|symbol| !ui.fonts_mut(|fonts| fonts.has_glyph(&font, *symbol)))
                        .collect();
                    assert_eq!(missing, "", "{font:?}");
                }
            });
            output.textures_delta.clear();
        }
    }

    #[cfg(windows)]
    #[test]
    fn large_text_leaves_no_large_picture_behind() {
        let ctx = Context::default();
        let height = |size: f32| {
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                ui.label(RichText::new("2026").size(size));
            });
            output.textures_delta.clear();
            ctx.fonts(|fonts| fonts.image().resolution()[1])
        };
        let small = height(12.0);
        let large = height(200.0);
        assert!(large > small);
        assert_eq!(height(12.0), large);
        for _ in 0..2 {
            draw_glyphs_anew(&ctx);
            assert_eq!(height(12.0), small);
            assert_eq!(height(200.0), large);
        }
    }
}
