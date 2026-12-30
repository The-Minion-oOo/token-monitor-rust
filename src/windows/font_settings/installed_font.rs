//! The font files that Windows has.

use crate::desktop_look::fonts;
use eframe::egui::FontData;
use std::ptr::null_mut;
use std::sync::Arc;
use windows_sys::Win32::Foundation::LPARAM;
use windows_sys::Win32::Graphics::Gdi::*;

/// Enough of a font file to tell it from another.
const START: u32 = 4096;

/// The file of an installed font as Windows picks it for this weight. A `known` face from the
/// same file saves reading that again.
pub(super) fn face(
    name: &str,
    weight: u32,
    known: Option<&Arc<FontData>>,
) -> Option<Arc<FontData>> {
    unsafe extern "system" fn found(
        _: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        found: LPARAM,
    ) -> i32 {
        // SAFETY: `face` waits for this call and gives it its own flag.
        unsafe { *(found as *mut bool) = true };
        0
    }

    let mut wanted = LOGFONTW {
        lfWeight: weight as i32,
        lfCharSet: DEFAULT_CHARSET,
        lfOutPrecision: OUT_TT_ONLY_PRECIS,
        ..Default::default()
    };
    let letters: Vec<u16> = name.encode_utf16().collect();
    // Windows shows a font of its own for a name that is empty or too long.
    if letters.is_empty() || letters.len() >= wanted.lfFaceName.len() {
        return None;
    }
    wanted.lfFaceName[..letters.len()].copy_from_slice(&letters);
    let mut exists = false;
    // SAFETY: Every handle is checked, used only here, and given back.
    let (file, names) = unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let flag = (&raw mut exists) as LPARAM;
        EnumFontFamiliesExW(dc, &wanted, Some(found), flag, 0);
        let font = if exists {
            CreateFontIndirectW(&wanted)
        } else {
            null_mut()
        };
        let mut data = (None, Vec::new());
        if !font.is_null() {
            let before = SelectObject(dc, font);
            let length = |table: u32| match GetFontData(dc, table, 0, null_mut(), 0) {
                size if size == GDI_ERROR as u32 => 0,
                size => size,
            };
            let read = |table: u32, size: u32| {
                let mut bytes = vec![0; size as usize];
                let read = GetFontData(dc, table, 0, bytes.as_mut_ptr().cast(), size);
                bytes.truncate(if read == size { size as usize } else { 0 });
                bytes
            };
            let names = u32::from_le_bytes(*b"name");
            let collection = u32::from_le_bytes(*b"ttcf");
            let whole = if length(collection) > 0 {
                collection
            } else {
                0
            };
            let size = length(whole);
            // The start of a file lists its tables with their checksums.
            let start = read(whole, size.min(START));
            let same = |known: &&Arc<FontData>| {
                known.bytes().len() == size as usize && known.bytes().starts_with(&start)
            };
            let file = known.filter(same).map(|known| known.font.clone());
            let file = file.unwrap_or_else(|| Arc::new(read(whole, size)));
            data = (Some(file), read(names, length(names)));
            SelectObject(dc, before);
            DeleteObject(font);
        }
        DeleteDC(dc);
        data
    };
    let found = fonts::own(file?, &names, weight as f32)?;
    // Windows makes the other weight from the same face when the font has none.
    Some(match known.filter(|known| ***known == found) {
        Some(known) => known.clone(),
        None => found.into(),
    })
}
