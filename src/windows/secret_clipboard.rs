//! Copies a secret without leaving it in the Windows clipboard history.

use arboard::{Clipboard, Error, SetExtWindows};

/// Puts `secret` on the clipboard for one paste elsewhere. Windows keeps it out
/// of the clipboard history and doesn't sync it to other devices.
pub fn copy(_ctx: &eframe::egui::Context, secret: &str) -> Result<(), Error> {
    let mut clipboard = Clipboard::new()?;
    let result = clipboard
        .set()
        .exclude_from_history()
        .exclude_from_cloud()
        .text(secret);
    if matches!(&result, Err(error) if !matches!(error, Error::ClipboardOccupied)) {
        // The text may be there without its exclusions.
        let _ = clipboard.clear();
    }
    result
}
