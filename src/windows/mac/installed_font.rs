//! The font files that macOS knows.

use crate::desktop_look::fonts;
use eframe::egui::FontData;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSFontDescriptor, NSFontFamilyAttribute, NSFontSlantTrait, NSFontTraitsAttribute,
    NSFontWeightTrait,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSSet, NSString, NSURL, ns_string};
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
    let (path, style) = file(name, weight)?;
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

/// The file and the PostScript name of the upright face of this family that is closest to a weight.
/// Unlike the font manager, a description of a font can be used on every thread.
fn file(family: &str, weight: u32) -> Option<(String, String)> {
    let family = NSString::from_str(family);
    let own: &AnyObject = family.as_ref();
    // AppKit provides these names for as long as the app runs.
    let (family_key, traits_key, weight_key, slant_key) = unsafe {
        (
            NSFontFamilyAttribute,
            NSFontTraitsAttribute,
            NSFontWeightTrait,
            NSFontSlantTrait,
        )
    };
    let wanted = NSDictionary::from_slices(&[family_key], &[own]);
    // The dictionary has the name of a family, as this key asks for.
    let wanted = unsafe { NSFontDescriptor::fontDescriptorWithFontAttributes(Some(&wanted)) };
    let needed = NSSet::from_slice(&[family_key]);
    // AppKit says that it always answers with a list, but for a font that isn't installed there is
    // none.
    let faces: Option<Retained<NSArray<NSFontDescriptor>>> =
        unsafe { msg_send![&wanted, matchingFontDescriptorsWithMandatoryKeys: &*needed] };
    // Regular counts as 0 here and bold as 0.4.
    let target = if weight >= 600 { 0.4 } else { 0.0 };
    let distance = |face: &NSFontDescriptor| {
        let traits = face.objectForKey(traits_key)?;
        let traits = traits.downcast::<NSDictionary>().ok()?;
        let read = |key: &NSString| {
            let value = traits.objectForKey(key.as_ref())?;
            Some(value.downcast::<NSNumber>().ok()?.doubleValue())
        };
        let slant = read(slant_key).unwrap_or(0.0).abs();
        Some((read(weight_key).unwrap_or(0.0) - target).abs() + slant)
    };
    let faces = faces?.to_vec();
    let face = faces.iter().min_by(|a, b| {
        let [a, b] = [a, b].map(|face| distance(face).unwrap_or(f64::MAX));
        a.total_cmp(&b)
    })?;
    let file = face.objectForKey(ns_string!("NSCTFontFileURLAttribute"))?;
    let file = file.downcast::<NSURL>().ok()?.path()?.to_string();
    Some((file, face.postscriptName()?.to_string()))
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
