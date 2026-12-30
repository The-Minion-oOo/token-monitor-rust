//! The font files that macOS knows.

use crate::desktop_look::fonts;
use eframe::egui::FontData;
use objc2_app_kit::{NSFontManager, NSFontTraitMask};
use objc2_foundation::{NSString, NSURL, ns_string};
use skrifa::raw::{FileRef, TableProvider};
use std::sync::Arc;

/// The file of an installed font, in this weight if it has one. A `known` face from the same
/// file saves reading that again.
pub(super) fn face(
    name: &str,
    weight: u32,
    known: Option<&Arc<FontData>>,
) -> Option<Arc<FontData>> {
    if name.is_empty() {
        return None;
    }
    let family = name.to_owned();
    let (path, style) = dispatch2::run_on_main(move |mtm| {
        // These weights count from 0 to 15, and 5 is regular.
        let (traits, weight) = match weight >= 600 {
            true => (NSFontTraitMask::BoldFontMask, 9),
            false => (NSFontTraitMask::empty(), 5),
        };
        let family = NSString::from_str(&family);
        let font = NSFontManager::sharedFontManager(mtm)
            .fontWithFamily_traits_weight_size(&family, traits, weight, 12.0)?;
        let file = ns_string!("NSCTFontFileURLAttribute");
        let file = font.fontDescriptor().objectForKey(file)?;
        let file = file.downcast::<NSURL>().ok()?.path()?.to_string();
        Some((file, font.fontName().to_string()))
    })?;
    let bytes = std::fs::read(path).ok()?;
    let index = index(&bytes, &style);
    let same = known.filter(|known| known.bytes() == bytes.as_slice());
    let blob = same.map_or_else(|| Arc::new(bytes) as _, |known| known.font.clone());
    let found = fonts::own_face(blob, index, weight as f32)?;
    Some(match known.filter(|known| ***known == found) {
        Some(known) => known.clone(),
        None => found.into(),
    })
}

/// Which face of a collection has this PostScript name.
fn index(bytes: &[u8], style: &str) -> u32 {
    let Ok(FileRef::Collection(faces)) = FileRef::new(bytes) else {
        return 0;
    };
    let wanted = |face: u32| {
        let font = faces.get(face).ok()?;
        let names = font.name().ok()?;
        let strings = names.string_data();
        let mut records = names.name_record().iter();
        let id = skrifa::raw::types::NameId::POSTSCRIPT_NAME;
        let found = records.any(|record| {
            let text = record.string(strings).map(|text| text.to_string());
            record.name_id() == id && text.is_ok_and(|text| text == style)
        });
        found.then_some(face)
    };
    (0..faces.len()).find_map(wanted).unwrap_or(0)
}
