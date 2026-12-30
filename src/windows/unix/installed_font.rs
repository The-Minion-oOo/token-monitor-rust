//! The font files that fontconfig knows.

use crate::desktop_look::fonts;
use eframe::egui::FontData;
use std::process::{Command, Stdio};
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
    let mut command = Command::new("fc-match");
    // Its patterns give these characters a meaning.
    let family: String = name
        .chars()
        .flat_map(|letter| {
            let escaped = matches!(letter, '\\' | '-' | ':' | ',');
            escaped.then_some('\\').into_iter().chain([letter])
        })
        .collect();
    let style = if weight >= 600 { "bold" } else { "regular" };
    command
        .args(["-f", "%{file}\n%{index}\n%{family}\n"])
        .arg(format!("{family}:{style}"))
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let answer = String::from_utf8(command.output().ok()?.stdout).ok()?;
    let mut lines = answer.lines();
    let (file, index, families) = (lines.next()?, lines.next()?, lines.next()?);
    // It answers with another font when it doesn't have this one.
    let mut families = families.split(',').map(str::trim);
    if !families.any(|family| family.eq_ignore_ascii_case(name)) {
        return None;
    }
    // The upper half counts the named styles of a variable font.
    let index = index.parse::<u32>().ok()? & 0xffff;
    let bytes = std::fs::read(file).ok()?;
    let same = known.filter(|known| known.bytes() == bytes.as_slice());
    let blob = same.map_or_else(|| Arc::new(bytes) as _, |known| known.font.clone());
    let found = fonts::own_face(blob, index, weight as f32)?;
    Some(match known.filter(|known| ***known == found) {
        Some(known) => known.clone(),
        None => found.into(),
    })
}
