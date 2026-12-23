//! Installed system fonts for the desktop windows. A missing file keeps egui's own fonts.

use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::{FontData, FontDefinitions, FontFamily, RichText, Ui};
use std::path::PathBuf;
use std::sync::Arc;

const BOLD: &str = "bold";
const DISPLAY: &str = "display";

/// A file, the face inside it and a weight for variable fonts.
struct Face(&'static str, u32, Option<f32>);

#[cfg(windows)]
const FACES: [(&str, &[Face]); 3] = [
    ("interface", &[Face("consola.ttf", 0, None)]),
    (BOLD, &[Face("consolab.ttf", 0, None)]),
    (
        DISPLAY,
        &[Face("seguisb.ttf", 0, None), Face("segoeuib.ttf", 0, None)],
    ),
];
#[cfg(target_os = "macos")]
const FACES: [(&str, &[Face]); 3] = [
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
];
#[cfg(target_os = "linux")]
const FACES: [(&str, &[Face]); 3] = [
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
];

fn folder() -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        PathBuf::from(root).join("Fonts")
    } else if cfg!(target_os = "macos") {
        "/System/Library/Fonts".into()
    } else {
        "/usr/share/fonts".into()
    }
}

fn load(face: &Face) -> Option<FontData> {
    let bytes = std::fs::read(folder().join(face.0)).ok()?;
    // egui stops on a file it cannot parse.
    let known = [&[0, 1, 0, 0], b"true", b"OTTO", b"ttcf"];
    if !known.iter().any(|magic| bytes.starts_with(*magic)) {
        return None;
    }
    let mut data = FontData::from_owned(bytes);
    data.index = face.1;
    if face.0.starts_with("consola") {
        // Consolas keeps its line gap under the text, which would sit high in every row.
        data.tweak.y_offset_factor = 0.1;
    }
    if let Some(weight) = face.2 {
        data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
    }
    Some(data)
}

/// `translations` holds the glyphs of a language no other font covers.
pub(crate) fn definitions(translations: Option<&'static [u8]>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut shared = fonts.families[&FontFamily::Proportional].clone();
    // Hack has arrows and shapes that the proportional fonts lack.
    for name in &fonts.families[&FontFamily::Monospace] {
        if !shared.contains(name) {
            shared.push(name.clone());
        }
    }
    if let Some(bytes) = translations {
        let data = Arc::new(FontData::from_static(bytes));
        fonts.font_data.insert("translations".into(), data);
        shared.push("translations".into());
        let monospace = fonts.families.get_mut(&FontFamily::Monospace);
        monospace.expect("Font").push("translations".into());
    }
    fonts
        .families
        .insert(FontFamily::Proportional, shared.clone());
    for (name, faces) in FACES {
        let Some(data) = faces.iter().find_map(load) else {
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

fn named(ui: &Ui, name: &str) -> FontFamily {
    let family = FontFamily::Name(name.into());
    if ui.fonts(|fonts| fonts.definitions().families.contains_key(&family)) {
        family
    } else {
        FontFamily::Proportional
    }
}

/// Text in the real bold face. egui's own `strong` only changes the color.
pub(crate) fn bold(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).family(named(ui, BOLD)).strong()
}

/// Large totals.
pub(crate) fn display(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).family(named(ui, DISPLAY)).strong()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, FontId, RawInput};

    /// Every symbol in the interface needs a glyph, whichever of the fonts are installed.
    #[test]
    fn interface_symbols_have_glyphs() {
        for fonts in [definitions(None), {
            let mut fonts = definitions(None);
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
}
